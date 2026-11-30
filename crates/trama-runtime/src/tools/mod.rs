//! As tools nativas do turno de provider (H12) e o que elas dividem: o contrato de uma tool, o
//! conjunto que o modelo vê e o contexto de uma chamada.
//!
//! Uma tool nova implementa [`Tool`] e entra em [`ToolSet::native`]; o laço das rodadas e o
//! executor ([`Calls`]) não mudam. As tools do MCP entram por thread, com [`ToolSet::with`].
//!
//! Quando o turno é cancelado com uma chamada rodando, a chamada recebe a saída de cancelamento
//! (H22): a própria, numa tool que a grava, como o terminal com o que já mostrou, ou
//! [`INTERRUPTED`]. O que a tool devolve vai ao modelo, então as descrições, os
//! resultados e os erros das tools ficam em inglês, como os textos da referência que o modelo lê.

mod calls;
mod checkout;
mod fetch;
mod hooked;
mod html;
mod markdown;
mod mcp;
mod pages;
mod pointer;
mod read_thread;
mod read_tool_output;
mod sandbox;
pub mod settings_file;
pub mod skill;
mod terminal;
pub mod trama_settings;

use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use serde_json::Value;
use trama_llm::{CancellationToken, ToolDefinition};
pub use trama_tools::{INTERRUPTED, parse, path};

pub use crate::nested::NestedInstructions;
pub use calls::Calls;
pub use mcp::tools as mcp_tools;
pub use pages::Pages;
pub use terminal::{
    MAX_TERMINAL_TIMEOUT_SETTING, SANDBOX_SETTING, TerminalContext, TerminalSettings,
    describe_sandbox,
};
pub use trama_settings::SettingsAccess;
pub use trama_settings::noticed;

use crate::skills::TurnSkills;

/// A execução de uma chamada, que termina com a saída da tool.
pub type ToolFuture = Pin<Box<dyn Future<Output = ToolOutput> + Send>>;

/// Uma tool que o modelo pode chamar.
pub trait Tool: Send + Sync {
    /// O nome, a descrição e o schema do input, como o modelo os vê.
    fn definition(&self) -> ToolDefinition;

    /// Uma descrição curta da chamada, para quem acompanha o turno, como o caminho lido.
    fn summary(&self, input: &Value) -> String;

    /// Se uma saída maior que uma página fica guardada em páginas pelo executor, que mostra a
    /// primeira ao modelo. Uma tool que já devolve uma página só, ou que pagina a saída do seu
    /// jeito, diz que não.
    fn pages_long_output(&self) -> bool {
        true
    }

    /// Se, numa saída guardada em páginas, o modelo recebe a última no lugar da primeira: a mais
    /// recente de uma saída que cresce com o tempo, como a do terminal.
    fn latest_page_first(&self) -> bool {
        false
    }

    /// Executa a chamada com o input completo.
    fn run(&self, input: Value, context: ToolContext) -> ToolFuture;

    /// Se a chamada grava a própria saída de cancelamento: ela observa [`ToolContext::cancel`] e,
    /// cancelada, termina logo com o que fez até ali. A chamada de uma tool que não grava termina
    /// com [`INTERRUPTED`] assim que o turno é cancelado.
    fn records_cancellation(&self) -> bool {
        false
    }

    /// Se a tool tem o parâmetro `environment` e roda no ambiente que ele pede, ou no principal do
    /// turno (R05, J47). As outras rodam sempre na instância.
    fn runs_in_environments(&self) -> bool {
        false
    }

    /// Se a chamada que dá certo muda arquivos do checkout, como as tools de edição: o freio de
    /// repetição conta a rodada com ela como mudança no disco (H15).
    fn edits_files(&self) -> bool {
        false
    }
}

/// O que uma chamada enxerga do turno.
#[derive(Debug, Clone)]
pub struct ToolContext {
    /// Raiz comum de reserva das edições, inclusive entre a thread do workspace e as dos
    /// repositórios internos. Não amplia o acesso a caminhos, limitado por `root`.
    pub workspace_root: PathBuf,
    /// A raiz do checkout da thread, de onde saem os caminhos relativos.
    pub root: PathBuf,
    /// Os membros do workspace virtual, numa thread na raiz dele (K33).
    pub members: Vec<trama_tools::path::Member>,
    /// Onde o terminal começa: o membro principal, num workspace virtual (K34).
    pub start: Option<PathBuf>,
    /// The projects attached to the thread (#150), which the tools reach by alias.
    pub attached: Vec<trama_tools::path::Member>,
    /// The folder of the texts attached to the thread's messages, such as a large paste (L46),
    /// which `read_file` reads by their `attachment://` URI; `None` outside a turn.
    pub attachment_files: Option<PathBuf>,
    /// Os arquivos de instrução aninhados que as tools anexam ao que leem ou editam (H16).
    pub instructions: NestedInstructions,
    /// As saídas longas guardadas na thread.
    pub pages: Pages,
    /// The database the `read_thread` tool reads the instance's threads from; `None` outside a
    /// provider turn.
    pub threads: Option<crate::bridge::Bridge>,
    /// Cancelado quando o turno é cancelado com a chamada rodando.
    pub cancel: CancellationToken,
    /// O que os comandos do terminal enxergam além do checkout.
    pub terminal: TerminalContext,
    /// As settings da thread, que a tool `trama_settings` lê e muda; `None` fora de um turno.
    pub settings: Option<SettingsAccess>,
    /// As skills que a tool `skill` carrega; `None` fora de um turno.
    pub skills: Option<TurnSkills>,
    /// Os hooks que rodam em volta de cada chamada; `None` sem nenhum hook.
    pub hooks: Option<crate::hooks::Hooks>,
    /// O conjunto de redação do momento, com que as tools de arquivo leem o arquivo redigido
    /// para trocar os marcadores do modelo pelo valor (J38).
    pub redactions: trama_core::Redactions,
    /// Os ambientes do turno, onde as tools com o parâmetro `environment` rodam.
    pub environments: Arc<crate::environments::TurnEnvironments>,
    /// Os avisos do monitor da máquina para o agente, que entram no próximo resultado de tool
    /// (K28); `None` fora de um turno de provider.
    pub machine: Option<Arc<crate::machine::MachineNotices>>,
    /// O que a tool `merge_checkout` enxerga da thread isolada; `None` fora de um turno de
    /// provider.
    pub isolation: Option<crate::isolation::tool::IsolationAccess>,
    /// A base das edições externas da thread, que guarda o que as tools leem e gravam (#128);
    /// `None` fora de um turno de provider.
    pub external_edits: Option<Arc<crate::external_edits::ExternalEdits>>,
}

/// Os membros que as tools enxergam e onde o terminal começa, pelo escopo da thread: nada fora
/// de um workspace virtual.
pub fn members_of(
    scope: &trama_db::ThreadScope,
) -> (Vec<trama_tools::path::Member>, Option<PathBuf>) {
    let members = scope
        .members
        .iter()
        .map(|member| trama_tools::path::Member {
            alias: member.alias.clone(),
            root: member.root.clone(),
        })
        .collect();
    let start = scope.primary().map(|member| member.root.clone());
    (members, start)
}

/// The projects attached to the thread (#150), as the tools reach them.
pub fn attached_of(scope: &trama_db::ThreadScope) -> Vec<trama_tools::path::Member> {
    scope
        .attached_members
        .iter()
        .chain(&scope.attachments)
        .map(|member| trama_tools::path::Member {
            alias: member.alias.clone(),
            root: member.root.clone(),
        })
        .collect()
}

impl ToolContext {
    /// O que as tools do `trama-tools` enxergam da chamada: o checkout, a redação e o
    /// cancelamento.
    pub(crate) fn checkout(&self) -> trama_tools::Context {
        trama_tools::Context {
            workspace_root: self.workspace_root.clone(),
            root: self.root.clone(),
            members: self.members.clone(),
            attached: self.attached.clone(),
            start: self.start.clone(),
            redactions: self.redactions.clone(),
            cancel: self.cancel.clone(),
        }
    }
}

/// O que a tool devolve ao modelo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutput {
    pub content: String,
    /// Se a chamada falhou: o conteúdo diz por quê.
    pub is_error: bool,
    /// The time spent executing the tool, excluding hooks and result processing.
    pub(crate) duration_ms: Option<u64>,
    /// Candidatos lidos no disco; só são marcados como entregues quando o resultado é aceito.
    pub(crate) instructions: Vec<crate::nested::Found>,
    /// Os caminhos reais que a chamada leu ou gravou.
    pub(crate) touched: Vec<PathBuf>,
    /// O conteúdo dos arquivos que a chamada leu ou gravou, para a base das edições externas.
    pub(crate) seen: Vec<trama_tools::Seen>,
    /// O que os hooks da chamada acrescentaram para o modelo, depois da paginação.
    pub(crate) hook_context: Vec<String>,
    /// Os avisos dos hooks da chamada, gravados com o resultado.
    pub(crate) hook_notices: Vec<trama_core::HookNotice>,
    /// Se um hook da chamada pediu para o agente parar (`continue: false`).
    pub(crate) hook_halted: bool,
}

impl ToolOutput {
    pub fn ok(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: false,
            duration_ms: None,
            instructions: Vec::new(),
            touched: Vec::new(),
            seen: Vec::new(),
            hook_context: Vec::new(),
            hook_notices: Vec::new(),
            hook_halted: false,
        }
    }

    pub fn error(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: true,
            duration_ms: None,
            instructions: Vec::new(),
            touched: Vec::new(),
            seen: Vec::new(),
            hook_context: Vec::new(),
            hook_notices: Vec::new(),
            hook_halted: false,
        }
    }

    /// A saída de uma tool do `trama-tools`, com os arquivos de instrução aninhados dos caminhos
    /// que ela tocou.
    pub(crate) fn of(output: trama_tools::Output, instructions: &NestedInstructions) -> Self {
        let mut shown = if output.is_error {
            Self::error(output.content)
        } else {
            Self::ok(output.content)
        };
        shown.seen = output.seen;
        shown.with_instructions(instructions, &output.touched)
    }

    pub(crate) fn with_instructions(
        mut self,
        instructions: &NestedInstructions,
        touched: &[PathBuf],
    ) -> Self {
        self.instructions = instructions.collect(touched);
        self.touched = touched.to_vec();
        self
    }
}

impl From<Result<Self, String>> for ToolOutput {
    fn from(result: Result<Self, String>) -> Self {
        result.unwrap_or_else(Self::error)
    }
}

impl From<Result<String, String>> for ToolOutput {
    fn from(result: Result<String, String>) -> Self {
        match result {
            Ok(content) => Self::ok(content),
            Err(content) => Self::error(content),
        }
    }
}

/// As tools de um turno, na ordem em que o request as oferece.
pub struct ToolSet {
    tools: Vec<(ToolDefinition, Arc<dyn Tool>)>,
}

impl fmt::Debug for ToolSet {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_list()
            .entries(self.tools.iter().map(|(definition, _)| &definition.name))
            .finish()
    }
}

impl ToolSet {
    /// As tools nativas do Trama, com as duas formas de edição; [`ToolSet::for_model`] deixa a
    /// do modelo.
    pub fn native() -> Self {
        Self::new(vec![
            Arc::new(checkout::ReadFile),
            Arc::new(checkout::ListDirectory),
            Arc::new(checkout::Grep),
            Arc::new(read_tool_output::ReadToolOutput),
            Arc::new(read_thread::ReadThread),
            Arc::new(fetch::Fetch),
            Arc::new(checkout::EditFile),
            Arc::new(checkout::ApplyPatch),
            Arc::new(terminal::Terminal),
            Arc::new(trama_settings::TramaSettings),
            Arc::new(skill::LoadSkill),
        ])
    }

    /// As tools que o servidor MCP `trama-env` expõe aos agentes ACP (J37): as que rodam no
    /// ambiente do parâmetro `environment`, com input JSON.
    pub fn environments() -> Self {
        Self::new(vec![
            Arc::new(checkout::ReadFile),
            Arc::new(checkout::ListDirectory),
            Arc::new(checkout::Grep),
            Arc::new(checkout::EditFile),
            Arc::new(terminal::Terminal),
        ])
    }

    /// As tools sem a deste nome.
    #[must_use]
    pub fn without(&self, name: &str) -> Self {
        Self {
            tools: self
                .tools
                .iter()
                .filter(|(definition, _)| definition.name != name)
                .cloned()
                .collect(),
        }
    }

    /// As tools que um modelo vê (H12): `apply_patch` para quem aceita tool call livre, e
    /// `edit_file` para os outros.
    #[must_use]
    pub fn for_model(&self, freeform: bool) -> Self {
        let left_out = if freeform {
            trama_tools::edit_file::NAME
        } else {
            trama_tools::apply_patch::NAME
        };
        Self {
            tools: self
                .tools
                .iter()
                .filter(|(definition, _)| definition.name != left_out)
                .cloned()
                .collect(),
        }
    }

    /// Uma cópia destas tools com `extra` depois delas.
    #[must_use]
    pub fn plus(&self, extra: Vec<Arc<dyn Tool>>) -> Self {
        Self {
            tools: self.tools.clone(),
        }
        .with(extra)
    }

    /// Estas tools com `extra` depois delas, como as do MCP da thread.
    #[must_use]
    pub fn with(mut self, extra: Vec<Arc<dyn Tool>>) -> Self {
        self.tools
            .extend(extra.into_iter().map(|tool| (tool.definition(), tool)));
        self
    }

    pub(crate) fn new(tools: Vec<Arc<dyn Tool>>) -> Self {
        Self {
            tools: tools
                .into_iter()
                .map(|tool| (tool.definition(), tool))
                .collect(),
        }
    }

    /// O que o request oferece ao modelo.
    pub fn definitions(&self) -> Vec<ToolDefinition> {
        self.tools.iter().map(|(tool, _)| tool.clone()).collect()
    }

    /// A tool com este nome.
    pub fn get(&self, name: &str) -> Option<&Arc<dyn Tool>> {
        self.tools
            .iter()
            .find(|(tool, _)| tool.name == name)
            .map(|(_, tool)| tool)
    }
}

/// Uma chamada fora das rodadas de um turno, como a do `trama-env`: com os hooks do contexto em
/// volta, quando há, a saída redigida uma vez (J40) e o contexto dos hooks no fim dela. Uma tool
/// com o parâmetro `environment` leva aos hooks o ambiente remoto que ela mira (J05).
pub async fn call_alone(
    tool: Arc<dyn Tool>,
    name: &str,
    id: &str,
    input: Value,
    context: ToolContext,
) -> ToolOutput {
    let environment = if tool.runs_in_environments() {
        context
            .environments
            .resolve(&input)
            .ok()
            .filter(|environment| *environment != crate::environments::TurnEnvironment::Local)
            .map(|environment| environment.name().to_owned())
    } else {
        None
    };
    let run = match context.hooks.clone() {
        Some(hooks) => hooked::call(
            hooks,
            tool,
            hooked::Called {
                name: name.to_owned(),
                id: id.to_owned(),
                environment,
            },
            input,
            context,
        ),
        None => calls::execution(tool.as_ref(), input, context),
    };
    let mut output = run.await;
    for context in std::mem::take(&mut output.hook_context) {
        output.content = format!("{}\n\n{context}", output.content);
    }
    output
}

/// Roda `work` numa thread de bloqueio: as tools de arquivo leem o disco de forma síncrona.
pub fn blocking<O: Into<ToolOutput> + Send + 'static>(
    work: impl FnOnce() -> O + Send + 'static,
) -> ToolFuture {
    Box::pin(async move {
        tokio::task::spawn_blocking(work).await.map_or_else(
            |_| ToolOutput::error("The tool stopped before finishing."),
            Into::into,
        )
    })
}
