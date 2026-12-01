//! Os ambientes de um turno de provider (R02, R04, R05, R06, R09, R16, J47 e J48): o
//! `@localmachine` e os citados no prompt que abriu o turno, o principal, a conexão com cada
//! remoto e o bloco que diz isso ao modelo.
//!
//! As tools de arquivo, o `grep` e o `terminal` têm o parâmetro `environment`; sem ele, a tool roda
//! no principal. Um valor fora do turno volta como erro sem rodar nada e sem abrir conexão. O
//! system prompt fica com o texto fixo da seção `## Environment`, e o resto vai no bloco do turno,
//! que substitui o anterior e só volta quando muda, para a lista mudar sem quebrar o cache (J33).

use std::collections::HashMap;
use std::fmt::{self, Write as _};
use std::sync::Arc;

use serde_json::Value;
use tokio::sync::mpsc;
use trama_core::{CheckoutId, Turn};
use trama_db::TurnEnvironments as Recorded;
use trama_remote_protocol::{SearchParams, SearchResult, method};

use super::{Connection, EnvironmentName, LOCAL_MACHINE, SERVER_NAME, TurnEnvironment};
use crate::round::TurnContext;
use crate::state_block::{Sending, StateBlock};
use crate::{Runtime, RuntimeError, TurnEvent};

/// O parâmetro de ambiente das tools (J47).
pub const PARAMETER: &str = "environment";

/// A linha do `apply_patch`, de input livre, que diz o ambiente do patch.
pub const PATCH_LINE: &str = "*** Environment:";

/// O começo do patch, depois do qual vem a linha do ambiente.
const PATCH_BEGIN: &str = "*** Begin Patch";

/// O bloco do turno, como o `<execution-environment>` da referência.
const BLOCK: StateBlock = StateBlock("execution-environment");

/// As tools do `trama-env` que o bloco de um turno ACP cita.
const SERVER_TOOLS: &str = "`read_file`, `list_directory`, `grep`, `edit_file` and `terminal`";

/// Como quem roda o turno alcança os ambientes dele.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvironmentAccess {
    /// Pelas tools do turno de provider, com o parâmetro `environment`.
    Tools,
    /// Pelas tools do servidor MCP `trama-env`, num turno ACP.
    Server,
    /// Pelo `ssh_config` do turno e pelo `docker exec`, num turno ACP sem o `trama-env`.
    Shell,
}

/// As tools que rodam sempre na instância, que o bloco cita.
const LOCAL_TOOLS: &str =
    "`fetch`, `trama_settings`, `skill`, `read_tool_output` and the MCP tools";

/// Onde uma chamada roda.
#[derive(Debug, Clone)]
pub enum Placement {
    /// Na máquina local, no checkout da thread.
    Local,
    /// Num ambiente remoto, pelo `trama-remote` da conexão.
    Remote {
        name: EnvironmentName,
        connection: Arc<Connection>,
    },
}

/// Os ambientes de um turno: os citados, o principal e a conexão com cada remoto.
#[derive(Clone, Default)]
pub struct TurnEnvironments {
    cited: Vec<TurnEnvironment>,
    principal: Option<TurnEnvironment>,
    divergences: Vec<String>,
    connections: HashMap<String, Result<Arc<Connection>, String>>,
    events: Option<mpsc::UnboundedSender<TurnEvent>>,
}

impl fmt::Debug for TurnEnvironments {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TurnEnvironments")
            .field("cited", &self.cited)
            .field("principal", &self.principal)
            .finish_non_exhaustive()
    }
}

impl TurnEnvironments {
    /// Os ambientes de um turno com estes citados, na ordem do prompt: o primeiro é o principal.
    pub fn new(
        cited: Vec<TurnEnvironment>,
        divergences: Vec<String>,
        connections: HashMap<String, Result<Arc<Connection>, String>>,
    ) -> Self {
        Self {
            principal: cited.first().cloned(),
            cited,
            divergences,
            connections,
            events: None,
        }
    }

    /// Os mesmos ambientes, com os avisos de reconexão mandados aos eventos do turno.
    #[must_use]
    pub fn with_events(mut self, events: mpsc::UnboundedSender<TurnEvent>) -> Self {
        self.events = Some(events);
        self
    }

    /// O ambiente principal (R09): o primeiro citado, ou o `@localmachine`.
    pub fn principal(&self) -> TurnEnvironment {
        self.principal.clone().unwrap_or(TurnEnvironment::Local)
    }

    /// Os ambientes remotos citados, na ordem do prompt.
    pub fn remotes(&self) -> impl Iterator<Item = &EnvironmentName> {
        self.cited
            .iter()
            .filter_map(|environment| match environment {
                TurnEnvironment::Named(name) => Some(name),
                TurnEnvironment::Local => None,
            })
    }

    /// Os valores que o `environment` aceita no turno: o principal primeiro, depois o
    /// `@localmachine` e os outros citados.
    pub fn accepted(&self) -> Vec<TurnEnvironment> {
        let mut accepted = vec![self.principal()];
        for environment in std::iter::once(&TurnEnvironment::Local).chain(&self.cited) {
            if !accepted.contains(environment) {
                accepted.push(environment.clone());
            }
        }
        accepted
    }

    /// O ambiente que o input pede, ou o principal sem o parâmetro; um valor fora do turno é o
    /// erro que o modelo lê, com os valores aceitos.
    pub fn resolve(&self, input: &Value) -> Result<TurnEnvironment, String> {
        let Some(asked) = asked(input)? else {
            return Ok(self.principal());
        };
        let name = asked.strip_prefix('@').unwrap_or(&asked);
        self.accepted()
            .into_iter()
            .find(|environment| environment.name() == name)
            .ok_or_else(|| {
                format!(
                    "`{asked}` is not an environment of this turn, so the call did not run. The \
                     `{PARAMETER}` parameter accepts {}. Without it, the call runs in {}, the \
                     main environment. An environment counts only in the turn whose prompt cites \
                     it.",
                    listed(&self.accepted()),
                    shown(&self.principal()),
                )
            })
    }

    /// Onde a chamada com este input roda.
    pub fn placement(&self, input: &Value) -> Result<Placement, String> {
        match self.resolve(input)? {
            TurnEnvironment::Local => Ok(Placement::Local),
            TurnEnvironment::Named(name) => match self.connections.get(name.as_str()) {
                Some(Ok(connection)) => Ok(Placement::Remote {
                    name,
                    connection: Arc::clone(connection),
                }),
                Some(Err(error)) => Err(format!(
                    "The environment `@{name}` is not connected, so the call did not run: {error}"
                )),
                None => Err(format!(
                    "The environment `@{name}` is not connected, so the call did not run."
                )),
            },
        }
    }

    /// Manda aos eventos do turno os avisos de reconexão que a conexão deixou.
    pub fn notify(&self, connection: &Connection) {
        let notices = connection.take_notices();
        if let Some(events) = &self.events {
            for notice in notices {
                let _ = events.send(TurnEvent::EnvironmentNotice { notice });
            }
        }
    }

    /// O bloco do turno: os ambientes, o principal, a falta de sandbox nos remotos e a
    /// divergência de branch da conferência.
    pub fn block(&self) -> String {
        self.block_by(EnvironmentAccess::Tools)
    }

    /// O bloco do turno para quem alcança os ambientes por `reach`: o mesmo do turno de provider,
    /// com a frase que diz como cada ambiente é alcançado.
    pub(crate) fn block_by(&self, reach: EnvironmentAccess) -> String {
        let intro = match reach {
            EnvironmentAccess::Tools => format!(
                "The environments of this turn, which the `{PARAMETER}` parameter of \
                 `read_file`, `list_directory`, `grep`, `edit_file`, `apply_patch` and `terminal` \
                 accepts:"
            ),
            EnvironmentAccess::Server => format!(
                "The environments of this turn, which the `{PARAMETER}` parameter of the \
                 {SERVER_TOOLS} tools of the `{SERVER_NAME}` MCP server accepts:"
            ),
            EnvironmentAccess::Shell => {
                "The environments of this turn, which the commands in this turn's prompt reach:"
                    .to_owned()
            }
        };
        let mut block = format!("{intro}\n");
        for environment in self.accepted() {
            let main = if environment == self.principal() {
                " (main)"
            } else {
                ""
            };
            let what = match &environment {
                TurnEnvironment::Local => {
                    "the person's computer, where Trama runs, in the local checkout".to_owned()
                }
                TurnEnvironment::Named(name) => self.remote_line(name),
            };
            let _ = writeln!(block, "- {}{main}: {what}", shown(&environment));
        }
        let local = shown(&TurnEnvironment::Local);
        let principal = shown(&self.principal());
        let _ = match reach {
            EnvironmentAccess::Tools => writeln!(
                block,
                "Without `{PARAMETER}`, a tool runs in {principal}, the main environment. \
                 {LOCAL_TOOLS} always run on {local}.",
            ),
            EnvironmentAccess::Server => writeln!(
                block,
                "Without `{PARAMETER}`, a `{SERVER_NAME}` tool runs in {principal}, the main \
                 environment. Your own tools always run on {local}.",
            ),
            EnvironmentAccess::Shell => writeln!(block, "Your own tools always run on {local}."),
        };
        for divergence in &self.divergences {
            let _ = writeln!(block, "{divergence}");
        }
        BLOCK.wrap(&block)
    }

    /// Os ambientes remotos citados que conectaram, com a conexão de cada um, na ordem do prompt.
    pub(crate) fn connected(&self) -> Vec<(EnvironmentName, Arc<Connection>)> {
        self.remotes()
            .filter_map(|name| match self.connections.get(name.as_str()) {
                Some(Ok(connection)) => Some((name.clone(), Arc::clone(connection))),
                _ => None,
            })
            .collect()
    }

    /// Os remotos citados, como o modelo os escreve.
    pub(crate) fn cited_remotes(&self) -> String {
        let remotes: Vec<TurnEnvironment> = self
            .remotes()
            .cloned()
            .map(TurnEnvironment::Named)
            .collect();
        listed(&remotes)
    }

    fn remote_line(&self, name: &EnvironmentName) -> String {
        let root = self
            .connections
            .get(name.as_str())
            .and_then(|connection| connection.as_ref().ok())
            .map(|connection| connection.params().root.display().to_string())
            .filter(|root| !root.is_empty());
        let place = root.map_or_else(
            || "the remote environment".to_owned(),
            |root| format!("the checkout at `{root}` in the remote environment"),
        );
        format!(
            "{place} `{name}`, reached through Trama. Its files and commands are on that machine, \
             outside the local checkout, and its terminal runs without a sandbox."
        )
    }

    /// O que o turno grava dos ambientes dele.
    fn recorded(&self, block: Option<String>) -> Recorded {
        Recorded {
            environments: self
                .cited
                .iter()
                .map(|environment| environment.name().to_owned())
                .collect(),
            principal: self.principal().name().to_owned(),
            divergences: self.divergences.clone(),
            block,
        }
    }
}

/// O `environment` do input: o campo de um input JSON, ou a linha do `apply_patch`.
fn asked(input: &Value) -> Result<Option<String>, String> {
    match input {
        Value::Object(fields) => match fields.get(PARAMETER) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(name)) => Ok(Some(name.trim().to_owned())),
            Some(_) => Err(format!(
                "Invalid input: `{PARAMETER}` must be a string, like `@localmachine`."
            )),
        },
        Value::String(patch) => Ok(patch_line(patch).map(|(_, name)| name.to_owned())),
        _ => Ok(None),
    }
}

/// A linha do ambiente do patch, logo depois do começo, e o valor dela.
fn patch_line(patch: &str) -> Option<(&str, &str)> {
    let mut lines = patch.lines().skip_while(|line| line.trim().is_empty());
    if lines.next()?.trim() != PATCH_BEGIN {
        return None;
    }
    let line = lines.next()?;
    let name = line.trim().strip_prefix(PATCH_LINE)?.trim();
    Some((line, name))
}

/// O input sem o `environment`, como a tool do `trama-tools` o recebe.
pub fn without_environment(input: Value) -> Value {
    match input {
        Value::Object(mut fields) => {
            fields.remove(PARAMETER);
            Value::Object(fields)
        }
        Value::String(patch) => match patch_line(&patch) {
            Some((line, _)) => {
                let kept: Vec<&str> = patch.lines().filter(|kept| *kept != line).collect();
                let mut text = kept.join("\n");
                if patch.ends_with('\n') {
                    text.push('\n');
                }
                Value::String(text)
            }
            None => Value::String(patch),
        },
        other => other,
    }
}

/// O ambiente como o modelo o escreve.
fn shown(environment: &TurnEnvironment) -> String {
    format!("`@{}`", environment.name())
}

fn listed(environments: &[TurnEnvironment]) -> String {
    environments
        .iter()
        .map(shown)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Um caminho do checkout remoto que a busca fuzzy achou num ambiente.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct EnvironmentFileMatch {
    /// O caminho, relativo à raiz do checkout remoto.
    pub path: String,
    /// Quanto o caminho casa com a consulta.
    pub score: i32,
    /// O link do arquivo no ambiente, `trama://env/<nome>/<caminho>`.
    pub link: String,
}

impl Runtime {
    /// Os `limit` arquivos do checkout remoto do ambiente que mais casam com `query` pela busca
    /// fuzzy do `trama-remote` (J30, J32), do melhor para o pior, para o seletor do `@`. Cada um
    /// vem com o link dele no ambiente. A referência `@x` do prompt continua resolvendo no
    /// checkout local.
    pub async fn search_environment_files(
        &self,
        checkout: CheckoutId,
        name: &EnvironmentName,
        query: &str,
        limit: usize,
    ) -> Result<Vec<EnvironmentFileMatch>, RuntimeError> {
        let root = self
            .inner
            .db
            .run(move |db| Ok(db.checkout(checkout)?.root))
            .await?;
        let (settings, environment) = self.declared_environment(root, name).await?;
        // Sem o caminho do checkout, a sessão partiria do home do lado de lá (R07).
        if environment.path.is_none() {
            return Err(super::preflight::missing_path(name));
        }
        let repositories = self.repository_paths(checkout).await?;
        let connection = self
            .connection_for(&settings, &environment, repositories)
            .await?;
        let found: SearchResult = connection
            .call(
                method::FILES_SEARCH,
                SearchParams {
                    query: query.to_owned(),
                    limit: Some(limit),
                },
            )
            .await?;
        Ok(found
            .matches
            .into_iter()
            .map(|found| EnvironmentFileMatch {
                link: crate::references::environment_file_link(name.as_str(), &found.path),
                path: found.path,
                score: found.score,
            })
            .collect())
    }

    /// Os ambientes do turno, dos que ele gravou: com a conexão deste processo com cada remoto
    /// citado, a aberta pela conferência ou uma nova, com o `initialize` que as settings e o
    /// checkout da thread dão agora. Um turno sem registro fica só no `@localmachine`.
    pub(crate) async fn turn_environments(
        &self,
        turn: &Turn,
    ) -> Result<TurnEnvironments, RuntimeError> {
        let (id, thread) = (turn.id, turn.thread_id);
        let (recorded, checkout, root) = self
            .inner
            .db
            .run(move |db| {
                let checkout = db.thread(thread)?.checkout_id;
                Ok((
                    db.turn_environments(id)?,
                    checkout,
                    db.thread_scope(thread)?.root,
                ))
            })
            .await?;
        let Some(recorded) = recorded else {
            return Ok(TurnEnvironments::default());
        };
        let mut cited = Vec::new();
        let mut connections = HashMap::new();
        // As settings, os ambientes e os repositórios do checkout são lidos uma vez por turno, e só
        // quando ele cita um remoto.
        let declared = if recorded
            .environments
            .iter()
            .any(|name| name != LOCAL_MACHINE)
        {
            self.turn_declarations(root, checkout).await
        } else {
            Err(String::new())
        };
        for name in &recorded.environments {
            if name == LOCAL_MACHINE {
                cited.push(TurnEnvironment::Local);
                continue;
            }
            let Ok(parsed) = name.parse::<EnvironmentName>() else {
                continue;
            };
            let connection = match &declared {
                Ok((settings, found, repositories)) => match found.named(parsed.as_str()) {
                    Some(environment) => self
                        .connection_for(settings, environment, repositories.clone())
                        .await
                        .map_err(|error| error.to_string()),
                    None => {
                        Err(RuntimeError::UnknownEnvironment { name: name.clone() }.to_string())
                    }
                },
                Err(error) => Err(error.clone()),
            };
            connections.insert(name.clone(), connection);
            cited.push(TurnEnvironment::Named(parsed));
        }
        Ok(TurnEnvironments::new(
            cited,
            recorded.divergences,
            connections,
        ))
    }

    /// As settings do checkout, os ambientes declarados nelas e os repositórios que o turno
    /// enxerga, ou o erro de lê-los, como as tools o mostram.
    async fn turn_declarations(
        &self,
        root: std::path::PathBuf,
        checkout: CheckoutId,
    ) -> Result<(crate::Settings, super::Environments, Vec<String>), String> {
        let read = async {
            let (settings, workspace) = self.environment_settings(root).await?;
            let found = super::environments(&self.inner, &settings, workspace.as_ref()).await?;
            let repositories = self.repository_paths(checkout).await?;
            Ok::<_, RuntimeError>((settings, found, repositories))
        };
        read.await.map_err(|error| error.to_string())
    }
}

/// Grava os ambientes que o prompt do turno citou, com as divergências da conferência, antes de
/// o turno rodar.
pub fn prompt_environments(cited: &[TurnEnvironment], divergences: &[String]) -> Recorded {
    TurnEnvironments::new(cited.to_vec(), divergences.to_vec(), HashMap::new()).recorded(None)
}

pub fn record(
    db: &mut trama_db::Db,
    turn: trama_core::TurnId,
    cited: &[TurnEnvironment],
    divergences: &[String],
) -> Result<(), trama_db::DbError> {
    db.record_turn_environments(turn, &prompt_environments(cited, divergences))
}

/// Guarda os ambientes citados pelo envio, ou mantém os que o turno herdou da fila.
pub fn record_submission(
    db: &mut trama_db::Db,
    submitted: &trama_db::Submitted,
    cited: &[TurnEnvironment],
    divergences: &[String],
) -> Result<(), trama_db::DbError> {
    match submitted {
        trama_db::Submitted::Started { turn, .. } => {
            if !cited.is_empty() || db.turn_environments(turn.id)?.is_none() {
                record(db, turn.id, cited, divergences)?;
            }
        }
        trama_db::Submitted::Queued(queued) if !cited.is_empty() => {
            db.record_queued_environments(queued.id, &prompt_environments(cited, divergences))?;
        }
        trama_db::Submitted::Queued(_) => {}
    }
    Ok(())
}

/// Na primeira rodada do turno: grava o bloco que vale nele e, quando ele muda o que valia antes,
/// o manda ao modelo numa mensagem do turno. Sem bloco anterior na thread, vale o de um turno só no
/// `@localmachine`, que o system prompt já diz. Com o sandbox ligado, avisa uma vez por turno que
/// os remotos citados não têm sandbox (R16).
pub async fn opened(context: &TurnContext) -> Result<bool, RuntimeError> {
    let environments = &context.environments;
    if context.terminal.sandbox {
        for name in environments.remotes() {
            context.notify(TurnEvent::EnvironmentNotice {
                notice: format!(
                    "o sandbox do terminal não vale no ambiente `{name}`: lá os comandos rodam sem \
                     sandbox"
                ),
            });
        }
    }
    let sent = send_block(
        &context.inner,
        &context.turn,
        environments,
        environments.block(),
    )
    .await?;
    if sent {
        tracing::debug!(turn = %context.turn.id, "the turn sent a new environment block");
    }
    Ok(sent)
}

/// Grava o bloco que vale no turno e diz se ele vai ao modelo: só quando muda o que valia antes,
/// numa mensagem do turno. Sem bloco anterior na thread, vale o de um turno só no
/// `@localmachine`, que o system prompt já diz. Um turno que já gravou o bloco não o manda de novo.
pub async fn send_block(
    inner: &crate::runtime::Inner,
    turn: &Turn,
    environments: &TurnEnvironments,
    block: String,
) -> Result<bool, RuntimeError> {
    let (thread, turn) = (turn.thread_id, turn.id);
    let baseline = TurnEnvironments::default().block();
    // O bloco só do `@localmachine` muda de frase com quem alcança os ambientes, o provider ou o
    // agente ACP, mas diz o mesmo: trocar um pelo outro não manda bloco.
    let locals = [
        EnvironmentAccess::Tools,
        EnvironmentAccess::Server,
        EnvironmentAccess::Shell,
    ]
    .map(|reach| TurnEnvironments::default().block_by(reach));
    let recorded = environments.recorded(Some(block.clone()));
    inner
        .db
        .write(thread, move |db, version| {
            if db
                .turn_environments(turn)?
                .is_some_and(|current| current.block.is_some())
            {
                return Ok(false);
            }
            let previous = db
                .previous_environment_block(turn)?
                .unwrap_or_else(|| baseline.clone());
            // Entre dois blocos só do `@localmachine`, a frase muda e o conteúdo não.
            let compared = if locals.contains(&previous) && locals.contains(&block) {
                &previous
            } else {
                &block
            };
            let changed = Sending::decide(Some(&previous), compared, false, (false, false)).changed;
            if changed {
                crate::state_block::append_text(db, turn, block.clone(), version)?;
            }
            db.record_turn_environments(turn, &recorded)?;
            Ok(changed)
        })
        .await
}

/// Na primeira rodada depois de uma compactação da thread (nativa, de resumo ou do Jev): o
/// marcador pode ter tirado o bloco do contexto do modelo, e pela J48 o bloco volta quando o que o
/// modelo vê muda. Reenvia o bloco vigente do turno numa mensagem nova, como o `opened` fez na
/// primeira rodada. Sem ambiente citado, o bloco é o do `@localmachine` só, que o texto fixo do
/// system prompt já diz, e nada é reenviado.
pub async fn after_compaction(context: &TurnContext) -> Result<(), RuntimeError> {
    let block = context.environments.block();
    let alive = block != TurnEnvironments::default().block();
    if !Sending::decide(Some(&block), &block, true, (true, alive)).send() {
        return Ok(());
    }
    let turn = context.turn.id;
    context
        .inner
        .db
        .write(context.turn.thread_id, move |db, version| {
            crate::state_block::append_text(db, turn, block.clone(), version)
        })
        .await?;
    Ok(())
}

#[cfg(test)]
#[path = "turn_tests.rs"]
mod tests;
