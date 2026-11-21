//! O que o turno de provider relê das settings no começo de cada rodada (H53).
//!
//! As settings do turno valem a partir da rodada que as lê: o sandbox e o limite do terminal nas
//! chamadas dela, a retomada automática no fim do stream dela e a compactação antes do request
//! dela. O provider do turno é montado de novo quando a seção `providers.<id>` dele muda, e o
//! request da rodada já sai por ele. O modelo do turno não muda.
//!
//! Um arquivo que mudou para outra versão que vale dispara o `ConfigChange` antes de a rodada usá-la
//! ([`crate::config_change`]), e um bloqueio mantém a versão anterior. Os arquivos do Claude Code do
//! checkout também, na parte que o Trama lê deles: a rodada lê cada um uma vez, e todo o turno da
//! rodada usa essa versão. Um arquivo que mudou para
//! uma versão que não vale fica na última versão válida ([`crate::settings::LiveSettings`]); um
//! valor que o turno não consegue usar mantém o que valia.
//! Os dois saem em [`TurnEvent::SettingsRejected`], uma vez cada. Um hook que não vale fica de
//! fora da rodada, e os outros rodam: ele sai em [`TurnEvent::HooksLeftOut`], uma vez por turno.
//! Um servidor MCP que fica de fora sai em [`TurnEvent::McpServersLeftOut`], também uma vez.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::Value;
use trama_extensions::{ClaudeFiles, Homes};

use crate::config_change;
use crate::hooks;
use crate::mcp;
use crate::model::TurnModel;
use crate::provider_turn::TurnSettings;
use crate::providers;
use crate::round::TurnContext;
use crate::thread_settings;
use crate::{RuntimeError, Settings, TurnEvent, plugins};

/// O que as rodadas de um turno leram das settings.
#[derive(Debug)]
pub struct Reload {
    /// As settings do turno que valem agora.
    pub settings: TurnSettings,
    /// A seção do provider do turno na última leitura, `null` sem seção; `None` antes da primeira
    /// rodada.
    provider: Option<Value>,
    /// Os problemas já avisados no turno.
    warned: HashSet<String>,
}

impl Reload {
    /// Começa com as settings com que o turno foi preparado.
    pub fn new(settings: TurnSettings) -> Self {
        Self {
            settings,
            provider: None,
            warned: HashSet::new(),
        }
    }

    /// Relê as settings e as skills invocadas na thread para a rodada que começa e avisa das
    /// mudanças que não valem.
    pub async fn round(
        &mut self,
        context: &mut TurnContext,
        model: &mut TurnModel,
    ) -> Result<(), RuntimeError> {
        let settings = accepted(context).await?;
        for rejected in context.inner.live.take_rejected() {
            tracing::warn!(file = %rejected.file.display(), "settings file rejected; keeping its last valid version");
            context.notify(rejected.into());
        }
        match TurnSettings::read(&settings) {
            Ok(read) => self.settings = read,
            Err(error) => self.warn(context, error.to_string()),
        }
        context.auto_resume = self.settings.auto_resume;
        context.terminal = self.settings.terminal;
        let mcp = mcp::turn_tools(
            &context.inner,
            context.turn.thread_id,
            &context.root,
            &self.settings.mcp,
            model.model.freeform_tools,
        )
        .await;
        for problem in mcp.problems {
            if self.warned.insert(problem.clone()) {
                tracing::warn!(%problem, "MCP server left out of the turn");
                context.notify(TurnEvent::McpServersLeftOut {
                    problems: vec![problem],
                });
            }
        }
        context.tools = context.skills.tools(mcp.tools);
        context.mcp = mcp.hooks;
        let thread = context.turn.thread_id;
        let skills = context
            .inner
            .db
            .run(move |db| db.skill_invocations(thread))
            .await?;
        let mut hooks = hooks::list(
            &settings,
            context.inner.home.as_deref(),
            Some(&context.root),
        );
        hooks::add_skills(&mut hooks, &skills, &context.root);
        for problem in hooks.problems {
            if self.warned.insert(problem.clone()) {
                tracing::warn!(%problem, "hook left out of the round");
                context.notify(TurnEvent::HooksLeftOut {
                    problems: vec![problem],
                });
            }
        }
        context.hooks = Arc::new(hooks.catalog);
        let id = context.turn.model.provider_id.clone();
        let section = settings
            .get_at::<Value>(&[providers::SECTION, &id])
            .ok()
            .flatten()
            .unwrap_or(Value::Null);
        let changed = self
            .provider
            .replace(section.clone())
            .is_some_and(|previous| previous != section);
        if changed {
            match context.inner.providers.build(&id, &settings) {
                Ok(provider) => model.provider = provider,
                Err(error) => self.warn(context, error.to_string()),
            }
        }
        context.model.clone_from(model);
        Ok(())
    }

    /// Avisa um problema que o turno ainda não avisou.
    fn warn(&mut self, context: &TurnContext, problem: String) {
        if self.warned.insert(problem.clone()) {
            tracing::warn!(%problem, "settings value rejected; the turn keeps what it had");
            context.notify(TurnEvent::SettingsRejected {
                problems: vec![problem],
            });
        }
    }
}

/// As settings que valem na rodada: as de agora, com a versão dos arquivos do Claude Code fixada,
/// depois do `ConfigChange` das que a thread ainda não aceitou.
async fn accepted(context: &TurnContext) -> Result<Settings, RuntimeError> {
    let settings = context
        .inner
        .live_settings(context.settings_root.as_deref())?;
    let (settings, claude) = pin_claude(context, settings);
    let (settings, changed) = thread_settings::perceive(context, settings, &claude).await?;
    if changed.is_empty() {
        return Ok(settings);
    }
    config_change::perceive(context, settings, changed).await
}

/// As settings da rodada com a versão dos arquivos do Claude Code do checkout fixada, e essa
/// versão; nenhum arquivo com as fontes do Claude Code desligadas.
fn pin_claude(context: &TurnContext, settings: Settings) -> (Settings, ClaudeFiles) {
    if !plugins::claude_code_enabled(&settings) {
        return (settings, ClaudeFiles::default());
    }
    let homes = context.inner.home.as_deref().map(Homes::new);
    let files = settings.claude_files(homes.as_ref(), Some(&context.root));
    (settings.pinning(files.clone()), files)
}
