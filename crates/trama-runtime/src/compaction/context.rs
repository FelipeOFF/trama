//! How much of the model's context window the thread uses (#151), for the composer bar's ring
//! and its "View Context Breakdown".
//!
//! The use comes from the usage the database keeps of each request: the tokens of the thread's
//! last conversation request, with its response. A compaction after that request lowers it: what
//! the request carried besides the messages (the system prompt and the tool definitions) stays,
//! and the messages count as the thread reads now, from the markers.
//!
//! The breakdown (#168) is the reference's prompt structure: what the thread's next request
//! carries, in bytes. The messages count as the thread reads now; the system prompt and the tool
//! definitions as the last measured conversation request carried them. For older data,
//! what the measured use leaves besides the messages counts as the system prompt, at the local
//! estimate of 4 bytes per token.

use std::collections::HashMap;
use std::sync::Arc;

use trama_core::{
    Compaction, CompactionId, ContentBlock, Message, ModelRef, NativeCompaction, PromptStructure,
    Role, ThreadId, TokenUsage, external::ExternalBlock,
};
use trama_db::{RequestUsage, TurnRecord};

use super::view::{self, SUMMARY_INTRO};
use super::{CompactionSettings, NativeApi, flatten, trigger};
use crate::{ModelSpec, Runtime, RuntimeError, Settings, agents, model, pricing, tools};

/// The use of the thread's context window.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ContextUsage {
    /// The tokens the next request carries, as far as the usage tells; `None` before the thread's
    /// first measured request.
    pub used: Option<u64>,
    /// The context window of the thread's model, when its provider's catalog tells it. An
    /// external agent keeps its own.
    pub window: Option<u64>,
    /// The tokens at which a request compacts the thread, from the model's window (#168).
    pub compact_at: Option<u64>,
    /// Whether the automatic compaction at the trigger is on for the thread (#168, #180).
    pub automatic: bool,
    /// Whether the thread compacts by soft compaction ("Soft Compaction", #180).
    pub soft: bool,
    /// The model of the thread's last turn.
    pub model: Option<ModelRef>,
    pub breakdown: ContextBreakdown,
}

impl Default for ContextUsage {
    fn default() -> Self {
        Self {
            used: None,
            window: None,
            compact_at: None,
            automatic: true,
            soft: false,
            model: None,
            breakdown: ContextBreakdown::default(),
        }
    }
}

/// What the thread's next request carries, in bytes, as the reference's prompt structure (#168).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ContextBreakdown {
    pub system_prompt: u64,
    pub tool_definitions: u64,
    pub user_messages: u64,
    pub assistant_prose: u64,
    pub tool_inputs: u64,
    /// The tool results by tool, the largest first.
    pub tool_outputs: Vec<(String, u64)>,
    pub thinking: u64,
    /// The summary that replaces the compacted part of the thread.
    pub compaction: u64,
}

impl ContextBreakdown {
    /// The bytes of every tool result.
    pub fn tool_output_bytes(&self) -> u64 {
        self.tool_outputs.iter().map(|(_, bytes)| bytes).sum()
    }

    /// The bytes of everything the request carries.
    pub fn total(&self) -> u64 {
        self.system_prompt
            + self.tool_definitions
            + self.user_messages
            + self.assistant_prose
            + self.tool_inputs
            + self.tool_output_bytes()
            + self.thinking
            + self.compaction
    }

    /// The breakdown of the messages, with what the request carries besides them: the prompt the
    /// last measured request recorded or, without it, the tokens the use leaves besides the
    /// messages, as the system prompt.
    fn of(messages: &[Message], prompt: Option<PromptStructure>, besides: u64) -> Self {
        let mut breakdown = Self::default();
        let tools: HashMap<&str, &str> = messages
            .iter()
            .flat_map(|message| &message.content)
            .filter_map(|block| match block {
                ContentBlock::ToolUse { id, name, .. } => Some((id.as_str(), name.as_str())),
                _ => None,
            })
            .collect();
        let mut outputs: HashMap<String, u64> = HashMap::new();
        for message in messages {
            for block in &message.content {
                let bytes = bytes(block);
                let part = match block {
                    ContentBlock::Text { text } if text.starts_with(SUMMARY_INTRO) => {
                        &mut breakdown.compaction
                    }
                    ContentBlock::ToolUse { .. } => &mut breakdown.tool_inputs,
                    ContentBlock::ToolResult { tool_use_id, .. } => {
                        let tool = tools.get(tool_use_id.as_str()).copied().unwrap_or("tool");
                        outputs.entry(tool.to_owned()).or_default()
                    }
                    ContentBlock::Thinking(_) => &mut breakdown.thinking,
                    _ if !block.reaches_model() => continue,
                    _ => match message.role {
                        Role::Assistant => &mut breakdown.assistant_prose,
                        Role::User | Role::System => &mut breakdown.user_messages,
                    },
                };
                *part += bytes;
            }
        }
        breakdown.tool_outputs = outputs.into_iter().collect();
        breakdown
            .tool_outputs
            .sort_by(|(a_name, a), (b_name, b)| b.cmp(a).then_with(|| a_name.cmp(b_name)));
        let prompt = prompt.unwrap_or_else(|| PromptStructure {
            system_prompt: besides.saturating_mul(BYTES_PER_TOKEN),
            tool_definitions: 0,
        });
        breakdown.system_prompt = prompt.system_prompt;
        breakdown.tool_definitions = prompt.tool_definitions;
        breakdown
    }
}

/// The local estimate of the bytes of a token.
const BYTES_PER_TOKEN: u64 = 4;

/// The bytes of a block in the request, as its JSON.
fn bytes(block: &ContentBlock) -> u64 {
    serde_json::to_vec(block).map_or(0, |json| json.len() as u64)
}

/// The use split by what the request carries, in tokens. The parts add up to the use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Tokens {
    /// What the request carries besides the messages: the system prompt and the tool
    /// definitions.
    system_and_tools: u64,
    user_messages: u64,
    assistant_prose: u64,
    tool_inputs: u64,
    tool_outputs: u64,
    thinking: u64,
    /// The summary that replaces the compacted part of the thread.
    compaction: u64,
}

impl Tokens {
    const fn messages(&self) -> u64 {
        self.user_messages
            + self.assistant_prose
            + self.tool_inputs
            + self.tool_outputs
            + self.thinking
            + self.compaction
    }

    fn add(&mut self, role: Role, block: &ContentBlock) {
        let tokens = estimate(block);
        let part = match block {
            ContentBlock::Text { text } if text.starts_with(SUMMARY_INTRO) => &mut self.compaction,
            ContentBlock::ToolUse { .. } => &mut self.tool_inputs,
            ContentBlock::ToolResult { .. } => &mut self.tool_outputs,
            ContentBlock::Thinking(_) => &mut self.thinking,
            _ if !block.reaches_model() => return,
            _ => match role {
                Role::Assistant => &mut self.assistant_prose,
                Role::User | Role::System => &mut self.user_messages,
            },
        };
        *part += tokens;
    }

    fn of(messages: &[Message]) -> Self {
        let mut breakdown = Self::default();
        for message in messages {
            for block in &message.content {
                breakdown.add(message.role, block);
            }
        }
        breakdown
    }

    fn within(mut self, measured: u64) -> Self {
        let estimated = self.messages();
        if estimated > measured {
            for part in [
                &mut self.user_messages,
                &mut self.assistant_prose,
                &mut self.tool_inputs,
                &mut self.tool_outputs,
                &mut self.thinking,
                &mut self.compaction,
            ] {
                let scaled = u128::from(*part) * u128::from(measured) / u128::from(estimated);
                *part = u64::try_from(scaled).unwrap_or(measured);
            }
        }
        self.system_and_tools = measured - self.messages();
        self
    }
}

/// The tokens of a block, at the local estimate of 4 bytes per token.
fn estimate(block: &ContentBlock) -> u64 {
    serde_json::to_vec(block).map_or(0, |json| (json.len() as u64).div_ceil(4))
}

/// The tokens of a measured request in the context: what it read and what it answered.
const fn in_context(usage: &TokenUsage) -> u64 {
    usage
        .input
        .saturating_add(usage.cache_read)
        .saturating_add(usage.cache_write)
        .saturating_add(usage.output)
}

impl Runtime {
    /// How much of its model's context window the thread uses now (#151).
    pub async fn context_usage(&self, thread: ThreadId) -> Result<ContextUsage, RuntimeError> {
        self.context_usage_for_model(thread, None).await
    }

    /// Uses the composer's choice to estimate tool definitions before the first measured request.
    pub async fn context_usage_for_model(
        &self,
        thread: ThreadId,
        selected: Option<&ModelSpec>,
    ) -> Result<ContextUsage, RuntimeError> {
        let (transcript, last, manual, workspace_root) = self
            .inner
            .db
            .run(move |db| {
                let (transcript, last, manual) = db.load_context_snapshot(thread)?;
                let workspace = db.workspace_root(transcript.thread.workspace_id)?;
                Ok((transcript, last, manual, workspace))
            })
            .await?;
        let model = transcript
            .turns
            .last()
            .map(|record| record.turn.model.clone());
        let settings = self.inner.live_settings(workspace_root.as_deref()).ok();
        let compaction = match &settings {
            Some(settings) => super::settings::thread_compaction(&self.inner, thread, settings)
                .await
                .ok(),
            None => None,
        };
        let automatic = compaction
            .as_ref()
            .is_none_or(|compaction| compaction.automatic);
        let soft = compaction
            .as_ref()
            .is_some_and(|compaction| compaction.soft);
        if let Some(context) = agent_context(&transcript.turns) {
            let messages = flatten(transcript).0;
            let tokens = Tokens::of(&messages).within(context.used);
            return Ok(ContextUsage {
                used: Some(context.used),
                window: Some(context.size),
                automatic,
                soft,
                model,
                breakdown: ContextBreakdown::of(&messages, None, tokens.system_and_tools),
                ..ContextUsage::default()
            });
        }
        let last = last.filter(|request| {
            model.as_ref().is_none_or(|model| {
                model.provider_id == request.request.access_provider
                    || settings.as_ref().is_some_and(|settings| {
                        matches!(agents::external(settings, &model.provider_id), Ok(false))
                    })
            })
        });
        let request_turn = last
            .as_ref()
            .and_then(|request| request.request.round)
            .and_then(|round| {
                transcript
                    .turns
                    .iter()
                    .find(|turn| turn.turn.id == round.turn)
                    .map(|turn| turn.turn.model.clone())
            });
        let (messages, compactions) = flatten(transcript);
        let Some(last) = last else {
            let tool_definitions =
                self.estimated_tool_definitions(selected, model.as_ref(), settings.as_ref());
            return Ok(ContextUsage {
                automatic,
                soft,
                model,
                breakdown: estimated_breakdown(messages, &compactions, tool_definitions),
                ..ContextUsage::default()
            });
        };
        let now = view::of(messages.clone(), &compactions, api(&last.request));
        let tokens = measured_breakdown(messages, &compactions, &last.request, manual);
        let mut breakdown =
            ContextBreakdown::of(&now.messages, last.prompt, tokens.system_and_tools);
        if let Some(NativeCompaction::Responses {
            encrypted_content, ..
        }) = now.native
        {
            breakdown.compaction += encrypted_content.len() as u64;
        }
        let (window, compact_at) = self
            .window(&last.request, request_turn.as_ref(), settings.as_ref())
            .await;
        Ok(ContextUsage {
            used: Some(tokens.system_and_tools.saturating_add(tokens.messages())),
            window,
            compact_at,
            automatic,
            soft,
            model,
            breakdown,
        })
    }

    /// Estimates the native tool schemas without starting an external agent or connecting to MCP.
    fn estimated_tool_definitions(
        &self,
        selected: Option<&ModelSpec>,
        last_model: Option<&ModelRef>,
        settings: Option<&Settings>,
    ) -> u64 {
        let configured = settings.and_then(|settings| {
            settings
                .get::<ModelSpec>(model::MODEL_SETTING)
                .ok()
                .flatten()
        });
        let provider = selected
            .map(|model| model.provider.as_str())
            .or_else(|| last_model.map(|model| model.provider_id.as_str()))
            .or_else(|| configured.as_ref().map(|model| model.provider.as_str()));
        let external = provider.is_some_and(|provider| {
            provider == crate::CLAUDE_AGENT
                || settings.is_some_and(|settings| {
                    crate::auxiliary::is_external_agent(settings, provider).unwrap_or(true)
                })
        });
        if external {
            return 0;
        }
        // Only OpenAI and ChatGPT offer freeform tool calls (H12).
        let freeform = matches!(provider, Some("openai" | "chatgpt"));
        let subagents = settings
            .and_then(|settings| crate::subagents::TurnSubagents::read(settings, None).ok())
            .unwrap_or_default();
        let tools = crate::subagents::offered(
            crate::isolation::tool::offered(Arc::new(self.inner.tools.for_model(freeform))),
            &subagents,
        );
        let mut definitions = tools.definitions();
        if settings.is_some_and(|settings| {
            tools::TerminalSettings::read(settings).is_ok_and(|terminal| terminal.sandbox)
        }) {
            tools::describe_sandbox(&mut definitions);
        }
        serde_json::to_vec(&definitions).map_or(0, |json| json.len() as u64)
    }

    /// The context window of the model in its provider's catalog, with the trigger of the
    /// compaction in it; none for an external agent or when the catalog does not tell it.
    async fn window(
        &self,
        request: &RequestUsage,
        turn_model: Option<&ModelRef>,
        settings: Option<&Settings>,
    ) -> (Option<u64>, Option<u64>) {
        let Some(settings) = settings else {
            return (None, None);
        };
        if agents::external(settings, &request.access_provider).unwrap_or(true) {
            return (None, None);
        }
        let model = turn_model
            .filter(|turn| turn.provider_id == request.access_provider)
            .map_or(request.model.as_str(), |turn| turn.model_id.as_str());
        let spec = model::ModelSpec::new(&request.access_provider, model);
        match model::prepare(&self.inner.providers, settings, &spec, None).await {
            Ok(Ok(prepared)) => (
                prepared
                    .model
                    .context_window
                    .or_else(|| trigger::usable_window(&prepared.model)),
                self.compaction_trigger(&prepared.model, &spec, settings),
            ),
            _ => (None, None),
        }
    }

    fn compaction_trigger(
        &self,
        model: &trama_llm::Model,
        spec: &model::ModelSpec,
        settings: &Settings,
    ) -> Option<u64> {
        let compact_at = trigger::compact_at(model);
        let avoid =
            CompactionSettings::read(settings).is_ok_and(|settings| settings.avoid_long_context);
        let long_context = avoid
            .then(|| pricing::long_context_threshold(&self.inner, &spec.provider, &spec.model))
            .flatten();
        match long_context {
            Some(limit) => Some(compact_at.map_or(limit, |at| at.min(limit))),
            None => compact_at,
        }
    }
}

fn agent_context(turns: &[TurnRecord]) -> Option<trama_core::external::ContextUsage> {
    let provider = &turns.last()?.turn.model.provider_id;
    turns
        .iter()
        .rev()
        .take_while(|record| &record.turn.model.provider_id == provider)
        .flat_map(|record| record.messages.iter().rev())
        .flat_map(|message| message.content.iter().rev())
        .find_map(|block| match block {
            ContentBlock::External(ExternalBlock::Session(session)) => session.usage.clone(),
            _ => None,
        })
}

/// The native API whose markers the request of the provider reads.
fn api(request: &RequestUsage) -> Option<NativeApi> {
    match request.access_provider.as_str() {
        "openai" | "chatgpt" => Some(NativeApi::Responses),
        _ => None,
    }
}

fn estimated_breakdown(
    messages: Vec<Message>,
    compactions: &[Compaction],
    tool_definitions: u64,
) -> ContextBreakdown {
    let prompt = PromptStructure {
        system_prompt: 0,
        tool_definitions,
    };
    ContextBreakdown::of(
        &view::of(messages, compactions, None).messages,
        Some(prompt),
        0,
    )
}

fn measured_breakdown(
    messages: Vec<Message>,
    compactions: &[Compaction],
    last: &RequestUsage,
    manual: Option<CompactionId>,
) -> Tokens {
    let api = api(last);
    let total = in_context(&last.usage);
    let later = compactions.iter().position(|marker| {
        marker.created_at > last.requested_at
            || (Some(marker.id) == manual
                && last.round.is_some_and(|round| marker.turn_id == round.turn))
    });
    let Some(later) = later else {
        return Tokens::of(&view::of(messages, compactions, api).messages).within(total);
    };
    let before = view::of(messages.clone(), &compactions[..later], api);
    let before = Tokens::of(&before.messages);
    let now = Tokens::of(&view::of(messages, compactions, api).messages);
    let removed = before.messages().saturating_sub(now.messages());
    now.within(total.saturating_sub(removed))
}
