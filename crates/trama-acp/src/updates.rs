//! A tradução dos `session/update` do ACP v2 em eventos externos do Trama (G03).

use agent_client_protocol::schema::MaybeUndefined;
use agent_client_protocol::v2::schema;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use trama_core::external::{
    BackgroundWork, Command, CompactionPatch, CompactionStatus, ConfigCategory, ConfigChoice,
    ConfigChoices, ConfigGroup, ConfigOption, ConfigValue, Cost, Diff, DiffChange, ExternalContent,
    ExternalEvent, MessageKind, Notice, NoticeSeverity, Patch, Plan, PlanEntry, PlanPriority,
    PlanStatus, SessionMessagePatch, SessionState, SubagentPatch, TerminalExit, TerminalPatch,
    TerminalSize, ToolCallLocation, ToolCallPatch, ToolCallSection, ToolCallStatus, ToolKind,
};

/// O evento externo de um update, ou `None` quando o update não muda o conteúdo do turno.
///
/// Do `state_update` sai só o trabalho em background: quem decide o fim do turno é o turno.
pub(crate) fn translate(update: schema::SessionUpdate) -> Option<ExternalEvent> {
    use schema::SessionUpdate as Update;
    match update {
        Update::UserMessageChunk(chunk) => message_chunk(MessageKind::User, chunk),
        Update::AgentMessageChunk(chunk) => message_chunk(MessageKind::Agent, chunk),
        Update::AgentThoughtChunk(chunk) => message_chunk(MessageKind::Thought, chunk),
        Update::UserMessage(message) => {
            whole_message(MessageKind::User, message.message_id, message.content)
        }
        Update::AgentMessage(message) => {
            whole_message(MessageKind::Agent, message.message_id, message.content)
        }
        Update::AgentThought(message) => {
            whole_message(MessageKind::Thought, message.message_id, message.content)
        }
        Update::ToolCallUpdate(update) => Some(ExternalEvent::ToolCall(tool_call(update))),
        Update::ToolCallContentChunk(chunk) => Some(ExternalEvent::ToolCallContent {
            tool_call_id: chunk.tool_call_id.to_string(),
            section: section(chunk.content)?,
        }),
        Update::TerminalUpdate(update) => Some(ExternalEvent::Terminal(terminal(update))),
        Update::TerminalOutputChunk(chunk) => Some(ExternalEvent::TerminalOutput {
            terminal_id: chunk.terminal_id.to_string(),
            data: decode(&chunk.data)?,
        }),
        Update::PlanUpdate(update) => plan(update.plan),
        Update::PlanRemoved(removed) => Some(ExternalEvent::PlanRemoved {
            plan_id: removed.plan_id.to_string(),
        }),
        Update::Notice(notice) => Some(ExternalEvent::Notice(Notice {
            severity: match notice.severity {
                schema::NoticeSeverity::Warning => NoticeSeverity::Warning,
                schema::NoticeSeverity::Error => NoticeSeverity::Error,
                _ => NoticeSeverity::Info,
            },
            title: notice.title,
            description: notice.description,
        })),
        Update::CompactionUpdate(update) => Some(ExternalEvent::Compaction(CompactionPatch {
            compaction_id: update.compaction_id.to_string(),
            status: match update.status {
                schema::CompactionStatus::Completed => CompactionStatus::Completed,
                schema::CompactionStatus::Failed => CompactionStatus::Failed,
                schema::CompactionStatus::Cancelled => CompactionStatus::Cancelled,
                _ => CompactionStatus::InProgress,
            },
            summary: patch(update.summary, contents),
            error: patch(update.error, |error| error),
        })),
        Update::CompactionSummaryChunk(chunk) => Some(ExternalEvent::CompactionSummary {
            compaction_id: chunk.compaction_id.to_string(),
            content: content(chunk.content)?,
        }),
        Update::SessionInfoUpdate(info) => match info.title {
            MaybeUndefined::Undefined => None,
            MaybeUndefined::Null => Some(ExternalEvent::Title(None)),
            MaybeUndefined::Value(title) => Some(ExternalEvent::Title(Some(title))),
        },
        Update::UsageUpdate(usage) => Some(ExternalEvent::Usage {
            used: usage.used,
            size: usage.size,
            cost: patch_some(usage.cost, cost),
        }),
        Update::AvailableCommandsUpdate(update) => Some(ExternalEvent::Commands(
            update
                .available_commands
                .into_iter()
                .filter_map(command)
                .collect(),
        )),
        Update::ConfigOptionUpdate(update) => Some(ExternalEvent::ConfigOptions(
            update
                .config_options
                .into_iter()
                .filter_map(config_option)
                .collect(),
        )),
        Update::StateUpdate(state) => background_of(state).map(background),
        Update::SubagentUpdate(update) => Some(ExternalEvent::Subagent(SubagentPatch {
            title: patch(update.title, |title| title),
            description: patch(update.description, |description| description),
            state: patch_some(update.state, session_state),
            cwd: patch(update.cwd, path),
            additional_directories: patch(update.additional_directories, |directories| {
                directories.into_iter().map(path).collect()
            }),
            ..SubagentPatch::new(update.session_id.to_string())
        })),
        Update::SessionMessage(message) => {
            Some(ExternalEvent::SessionMessage(SessionMessagePatch {
                sender_session_id: patch(message.sender_session_id, |id| id.to_string()),
                recipient_session_id: patch(message.recipient_session_id, |id| id.to_string()),
                content: patch(message.content, contents),
                ..SessionMessagePatch::new(message.message_id.to_string())
            }))
        }
        Update::SessionMessageChunk(chunk) => Some(ExternalEvent::SessionMessageChunk {
            message_id: chunk.message_id.to_string(),
            content: content(chunk.content)?,
        }),
        _ => None,
    }
}

/// O patch de um campo: ausente não muda, `null` volta ao padrão, valor substitui.
fn patch<T, U>(value: MaybeUndefined<T>, map: impl FnOnce(T) -> U) -> Patch<U> {
    patch_some(value, |value| Some(map(value)))
}

/// Como [`patch`], mas um valor que `map` não reconhece deixa o campo como está.
fn patch_some<T, U>(value: MaybeUndefined<T>, map: impl FnOnce(T) -> Option<U>) -> Patch<U> {
    match value {
        MaybeUndefined::Undefined => Patch::Unchanged,
        MaybeUndefined::Null => Patch::Cleared,
        MaybeUndefined::Value(value) => map(value).map_or(Patch::Unchanged, Patch::Set),
    }
}

/// O trabalho em background que um `state_update` informa, se ele informa.
pub(crate) fn background_of(state: schema::StateUpdate) -> Option<Vec<schema::BackgroundWork>> {
    use schema::StateUpdate as State;
    match state {
        State::Running(running) => running.background,
        State::Idle(idle) => idle.background,
        State::RequiresAction(waiting) => waiting.background,
        State::Unknown(unknown) => unknown.background,
        _ => None,
    }
}

/// O trabalho em background, no lugar do anterior; o de um tipo desconhecido fica de fora.
pub(crate) fn background(work: Vec<schema::BackgroundWork>) -> ExternalEvent {
    use schema::BackgroundWork as Wire;
    let work = work
        .into_iter()
        .filter_map(|work| match work {
            Wire::Terminal(terminal) => Some(BackgroundWork::Terminal {
                terminal_id: terminal.terminal_id.to_string(),
            }),
            Wire::ToolCall(call) => Some(BackgroundWork::ToolCall {
                tool_call_id: call.tool_call_id.to_string(),
            }),
            Wire::Subagent(subagent) => Some(BackgroundWork::Subagent {
                session_id: subagent.session_id.to_string(),
            }),
            _ => {
                tracing::warn!("skipped background work of a kind the Trama does not show");
                None
            }
        })
        .collect();
    ExternalEvent::Background(work)
}

/// O que a sessão de um subagente está fazendo; um estado desconhecido não muda o anterior.
fn session_state(state: schema::StateUpdate) -> Option<SessionState> {
    use schema::StateUpdate as State;
    match state {
        State::Running(_) => Some(SessionState::Running),
        State::Idle(_) => Some(SessionState::Idle),
        State::RequiresAction(_) => Some(SessionState::RequiresAction),
        State::Unknown(_) => Some(SessionState::Unknown),
        _ => None,
    }
}

/// O custo da sessão. Um valor que não é número finito deixa o custo como estava.
fn cost(cost: schema::Cost) -> Option<Cost> {
    let Some(amount) = serde_json::Number::from_f64(cost.amount) else {
        tracing::warn!("kept the session cost: the agent reported a non-finite amount");
        return None;
    };
    Some(Cost {
        amount,
        currency: cost.currency,
    })
}

fn command(command: schema::AvailableCommand) -> Option<Command> {
    let schema::AvailableCommand::Command(command) = command else {
        tracing::warn!("skipped an available command of a kind the Trama does not show");
        return None;
    };
    Some(Command {
        name: command.name,
        description: command.description,
        input_hint: match command.input {
            Some(schema::AvailableCommandInput::Text(input)) => Some(input.hint),
            _ => None,
        },
    })
}

/// Uma opção de configuração. Categoria desconhecida fica sem categoria; tipo desconhecido
/// fica de fora.
pub(crate) fn config_option(option: schema::SessionConfigOption) -> Option<ConfigOption> {
    use schema::SessionConfigOptionCategory as Category;
    let value = match option.kind {
        schema::SessionConfigKind::Select(select) => ConfigValue::Select {
            current_value: select.current_value.to_string(),
            choices: match select.options {
                schema::SessionConfigSelectOptions::Ungrouped(choices) => {
                    ConfigChoices::Ungrouped(choices.into_iter().map(choice).collect())
                }
                schema::SessionConfigSelectOptions::Grouped(groups) => ConfigChoices::Grouped(
                    groups
                        .into_iter()
                        .map(|group| ConfigGroup {
                            group_id: group.group_id.to_string(),
                            name: group.name,
                            choices: group.options.into_iter().map(choice).collect(),
                        })
                        .collect(),
                ),
                _ => {
                    tracing::warn!("skipped a config option with choices the Trama does not read");
                    return None;
                }
            },
        },
        schema::SessionConfigKind::Boolean(boolean) => ConfigValue::Boolean {
            current_value: boolean.current_value,
        },
        _ => {
            tracing::warn!("skipped a config option of a type the Trama does not show");
            return None;
        }
    };
    Some(ConfigOption {
        config_id: option.config_id.to_string(),
        name: option.name,
        description: option.description,
        category: match option.category {
            Some(Category::Mode) => Some(ConfigCategory::Mode),
            Some(Category::Model) => Some(ConfigCategory::Model),
            Some(Category::ModelConfig) => Some(ConfigCategory::ModelConfig),
            Some(Category::ThoughtLevel) => Some(ConfigCategory::ThoughtLevel),
            _ => None,
        },
        value,
    })
}

fn choice(choice: schema::SessionConfigSelectOption) -> ConfigChoice {
    ConfigChoice {
        value: choice.value.to_string(),
        name: choice.name,
        description: choice.description,
    }
}

/// Os blocos de conteúdo do ACP no formato do Trama, sem os que o Trama não mostra.
fn contents(blocks: Vec<schema::ContentBlock>) -> Vec<ExternalContent> {
    blocks.into_iter().filter_map(content).collect()
}

/// Um plano em itens. O plano em markdown fica de fora: o Trama ainda não tem onde guardá-lo.
fn plan(plan: schema::PlanUpdateContent) -> Option<ExternalEvent> {
    let schema::PlanUpdateContent::Items(items) = plan else {
        tracing::warn!("skipped a plan in a format the Trama does not show");
        return None;
    };
    let entries = items
        .entries
        .into_iter()
        .map(|entry| PlanEntry {
            content: entry.content,
            priority: match entry.priority {
                schema::PlanEntryPriority::High => PlanPriority::High,
                schema::PlanEntryPriority::Low => PlanPriority::Low,
                _ => PlanPriority::Medium,
            },
            status: match entry.status {
                schema::PlanEntryStatus::InProgress => PlanStatus::InProgress,
                schema::PlanEntryStatus::Completed => PlanStatus::Completed,
                schema::PlanEntryStatus::Cancelled => PlanStatus::Cancelled,
                _ => PlanStatus::Pending,
            },
        })
        .collect();
    Some(ExternalEvent::Plan(Plan {
        plan_id: items.plan_id.to_string(),
        entries,
    }))
}

/// A saída de terminal, que vem em base64. Saída inválida fica de fora.
fn decode(data: &str) -> Option<Vec<u8>> {
    match BASE64_STANDARD.decode(data) {
        Ok(bytes) => Some(bytes),
        Err(error) => {
            tracing::warn!("skipped terminal output that is not base64: {error}");
            None
        }
    }
}

fn terminal(update: schema::TerminalUpdate) -> TerminalPatch {
    TerminalPatch {
        command: patch(update.command, |command| command),
        cwd: patch(update.cwd, path),
        output: patch_some(update.output, |output| decode(&output.data)),
        exit_status: patch(update.exit_status, |exit| TerminalExit {
            exit_code: exit.exit_code,
            signal: exit.signal,
        }),
        size: patch(update.size, |size| TerminalSize {
            cols: size.cols,
            rows: size.rows,
        }),
        ..TerminalPatch::new(update.terminal_id.to_string())
    }
}

fn path(path: schema::AbsolutePath) -> String {
    path.0.to_string_lossy().into_owned()
}

/// O patch do card de uma tool call. Status desconhecido não muda o card; tipo desconhecido
/// vira `other`.
pub(crate) fn tool_call(update: schema::ToolCallUpdate) -> ToolCallPatch {
    ToolCallPatch {
        name: patch(update.name, |name| name),
        title: patch(update.title, |title| title),
        kind: patch(update.kind, tool_kind),
        status: patch_some(update.status, tool_status),
        locations: patch(update.locations, |locations| {
            locations
                .into_iter()
                .map(|location| ToolCallLocation {
                    path: path(location.path),
                    line: location.line.map(|line| line.get()),
                })
                .collect()
        }),
        raw_input: patch(update.raw_input, |input| input),
        raw_output: patch(update.raw_output, |output| output),
        sections: patch(update.content, |content| {
            content.into_iter().filter_map(section).collect()
        }),
        ..ToolCallPatch::new(update.tool_call_id.to_string())
    }
}

fn tool_kind(kind: schema::ToolKind) -> ToolKind {
    use schema::ToolKind as Wire;
    match kind {
        Wire::Read => ToolKind::Read,
        Wire::Edit => ToolKind::Edit,
        Wire::Delete => ToolKind::Delete,
        Wire::Move => ToolKind::Move,
        Wire::Search => ToolKind::Search,
        Wire::Execute => ToolKind::Execute,
        Wire::Think => ToolKind::Think,
        Wire::Fetch => ToolKind::Fetch,
        Wire::SwitchMode => ToolKind::SwitchMode,
        _ => ToolKind::Other,
    }
}

fn tool_status(status: schema::ToolCallStatus) -> Option<ToolCallStatus> {
    use schema::ToolCallStatus as Wire;
    let status = match status {
        Wire::Pending => ToolCallStatus::Pending,
        Wire::InProgress => ToolCallStatus::InProgress,
        Wire::Paused => ToolCallStatus::Paused,
        Wire::Completed => ToolCallStatus::Completed,
        Wire::Failed => ToolCallStatus::Failed,
        Wire::Cancelled => ToolCallStatus::Cancelled,
        _ => {
            tracing::warn!("kept the status of a tool call that reported an unknown one");
            return None;
        }
    };
    Some(status)
}

/// Uma seção do card de tool call; o que o Trama não mostra fica de fora.
fn section(content: schema::ToolCallContent) -> Option<ToolCallSection> {
    use schema::ToolCallContent as Wire;
    let section = match content {
        Wire::Content(content) => ToolCallSection::Content(self::content(content.content)?),
        Wire::Diff(diff) => ToolCallSection::Diff(Diff {
            changes: diff.changes.into_iter().filter_map(change).collect(),
            patch: diff.patch.and_then(|patch| match patch.format {
                schema::DiffPatchFormat::GitPatch => Some(patch.text),
                _ => {
                    tracing::warn!("skipped a diff patch in a format the Trama does not read");
                    None
                }
            }),
        }),
        Wire::Terminal(terminal) => ToolCallSection::Terminal {
            terminal_id: terminal.terminal_id.to_string(),
        },
        Wire::Session(reference) => ToolCallSection::Subagent {
            session_id: reference.session_id.to_string(),
        },
        _ => {
            tracing::warn!("skipped tool call content of a kind the Trama does not show");
            return None;
        }
    };
    Some(section)
}

fn change(change: schema::DiffChange) -> Option<DiffChange> {
    use schema::DiffChangeOperation as Wire;
    let change = match change.operation {
        Wire::Add(change) => DiffChange::Add {
            path: path(change.path),
        },
        Wire::Delete(change) => DiffChange::Delete {
            path: path(change.path),
        },
        Wire::Modify(change) => DiffChange::Modify {
            path: path(change.path),
        },
        Wire::Move(change) => DiffChange::Move {
            old_path: path(change.old_path),
            path: path(change.path),
        },
        Wire::Copy(change) => DiffChange::Copy {
            old_path: path(change.old_path),
            path: path(change.path),
        },
        _ => {
            tracing::warn!("skipped a file change of an operation the Trama does not know");
            return None;
        }
    };
    Some(change)
}

fn message_chunk(kind: MessageKind, chunk: schema::ContentChunk) -> Option<ExternalEvent> {
    Some(ExternalEvent::MessageChunk {
        kind,
        message_id: chunk.message_id.to_string(),
        content: content(chunk.content)?,
    })
}

/// Uma mensagem inteira. Conteúdo ausente não muda a mensagem; `null` a esvazia.
fn whole_message(
    kind: MessageKind,
    message_id: schema::MessageId,
    content: MaybeUndefined<Vec<schema::ContentBlock>>,
) -> Option<ExternalEvent> {
    let content = match content {
        MaybeUndefined::Undefined => return None,
        MaybeUndefined::Null => Vec::new(),
        MaybeUndefined::Value(blocks) => contents(blocks),
    };
    Some(ExternalEvent::Message {
        kind,
        message_id: message_id.to_string(),
        content,
    })
}

/// Um bloco de conteúdo do ACP no formato do Trama; o que o Trama não mostra fica de fora.
pub(crate) fn content(block: schema::ContentBlock) -> Option<ExternalContent> {
    use schema::ContentBlock as Block;
    use schema::EmbeddedResourceResource as Resource;
    let content = match block {
        Block::Text(text) => ExternalContent::Text { text: text.text },
        Block::Image(image) => ExternalContent::Image {
            mime_type: image.mime_type.to_string(),
            data: image.data,
            uri: image.uri,
        },
        Block::Audio(audio) => ExternalContent::Audio {
            mime_type: audio.mime_type.to_string(),
            data: audio.data,
        },
        Block::ResourceLink(link) => ExternalContent::ResourceLink {
            uri: link.uri,
            name: link.name,
            title: link.title,
            description: link.description,
            mime_type: link.mime_type.map(|mime_type| mime_type.to_string()),
            size: link.size,
        },
        Block::Resource(embedded) => match embedded.resource {
            Resource::TextResourceContents(resource) => ExternalContent::TextResource {
                uri: resource.uri,
                mime_type: resource.mime_type.map(|mime_type| mime_type.to_string()),
                text: resource.text,
            },
            Resource::BlobResourceContents(resource) => ExternalContent::BlobResource {
                uri: resource.uri,
                mime_type: resource.mime_type.map(|mime_type| mime_type.to_string()),
                blob: resource.blob,
            },
            _ => return skipped("an embedded resource"),
        },
        _ => return skipped("a content block"),
    };
    Some(content)
}

fn skipped(what: &str) -> Option<ExternalContent> {
    tracing::warn!("skipped {what} of a kind the Trama does not show");
    None
}
