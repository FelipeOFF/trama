//! Conteúdo externo: o que um agente externo (ACP) faz num turno, no formato do agente (G03).
//!
//! Cada atualização do agente chega como um [`ExternalEvent`], e [`apply`] a aplica aos blocos da
//! mensagem do turno: mensagens chaveadas por `messageId`, cards de tool call atualizados por
//! patch, terminais, plano e o resto. Os tipos são do Trama; quem traduz o protocolo para eles é o
//! `trama-acp`.

mod binding;
mod event;
mod id;
pub use binding::SessionBinding;
pub use id::{SessionId, TerminalId, ToolCallId};
use std::path::PathBuf;
mod render;

pub use event::{
    CompactionPatch, ExternalEvent, Patch, SessionMessagePatch, SubagentPatch, TerminalPatch,
    ToolCallPatch, apply,
};
pub use render::as_text;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Um bloco de conteúdo externo dentro da mensagem de um turno.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "block", rename_all = "snake_case")]
pub enum ExternalBlock {
    /// Uma mensagem da pessoa, do agente ou um pensamento.
    Message(ExternalMessage),
    /// O card de uma tool call.
    ToolCall(ExternalToolCall),
    /// Um terminal do agente, com a saída.
    Terminal(ExternalTerminal),
    /// O plano do agente.
    Plan(Plan),
    /// Um aviso do agente para a pessoa, fora do histórico da sessão.
    Notice(Notice),
    /// Uma compactação do contexto da sessão.
    Compaction(Compaction),
    /// Um subagente aberto pela sessão.
    Subagent(Subagent),
    /// Uma mensagem mandada a outra sessão ou recebida dela.
    SessionMessage(SessionMessage),
    /// O estado da sessão do agente, num bloco só por mensagem.
    Session(ExternalSession),
}

/// Uma mensagem chaveada pelo `messageId` do agente.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalMessage {
    /// De quem é a mensagem.
    pub kind: MessageKind,
    pub message_id: String,
    /// O conteúdo, em ordem.
    pub content: Vec<ExternalContent>,
}

/// De quem é uma mensagem externa.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    /// A pessoa.
    User,
    /// A resposta do agente.
    Agent,
    /// O pensamento do agente.
    Thought,
}

/// Um pedaço do conteúdo de uma mensagem externa.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExternalContent {
    /// Texto.
    Text { text: String },
    /// Uma imagem em base64.
    Image {
        mime_type: String,
        data: String,
        /// De onde a imagem veio.
        uri: Option<String>,
    },
    /// Um áudio em base64.
    Audio { mime_type: String, data: String },
    /// Um link para um recurso que o agente pode ler.
    ResourceLink {
        uri: String,
        name: String,
        title: Option<String>,
        description: Option<String>,
        mime_type: Option<String>,
        /// O tamanho em bytes.
        size: Option<u64>,
    },
    /// O texto de um recurso, embutido.
    TextResource {
        uri: String,
        mime_type: Option<String>,
        text: String,
    },
    /// Os bytes de um recurso, embutidos em base64.
    BlobResource {
        uri: String,
        mime_type: Option<String>,
        blob: String,
    },
}

/// O card de uma tool call do agente, chaveado pelo `toolCallId`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalToolCall {
    pub tool_call_id: ToolCallId,
    /// O nome da tool no agente.
    pub name: Option<String>,
    /// O que a tool está fazendo, para a pessoa ler.
    pub title: Option<String>,
    pub kind: ToolKind,
    pub status: ToolCallStatus,
    /// Os arquivos que a tool toca.
    pub locations: Vec<ToolCallLocation>,
    /// O input da tool, como o agente mandou.
    pub raw_input: Option<Value>,
    /// O output da tool, como o agente mandou.
    pub raw_output: Option<Value>,
    /// As seções de conteúdo do card, em ordem.
    pub sections: Vec<ToolCallSection>,
}

impl ExternalToolCall {
    /// Um card novo, com os valores padrão do protocolo.
    pub fn new(tool_call_id: impl Into<ToolCallId>) -> Self {
        Self {
            tool_call_id: tool_call_id.into(),
            name: None,
            title: None,
            kind: ToolKind::default(),
            status: ToolCallStatus::default(),
            locations: Vec::new(),
            raw_input: None,
            raw_output: None,
            sections: Vec::new(),
        }
    }
}

/// O tipo de uma tool call, que escolhe o ícone e o tratamento do card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Read,
    Edit,
    Delete,
    Move,
    Search,
    Execute,
    Think,
    Fetch,
    SwitchMode,
    #[default]
    Other,
}

/// Em que pé está uma tool call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallStatus {
    #[default]
    Pending,
    InProgress,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

/// Um arquivo que uma tool call toca.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCallLocation {
    /// Caminho absoluto.
    pub path: String,
    /// A linha, a partir de 1.
    pub line: Option<u32>,
}

/// Uma seção do card de tool call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "section", rename_all = "snake_case")]
pub enum ToolCallSection {
    /// Conteúdo produzido pela tool.
    Content(ExternalContent),
    /// As mudanças de arquivo da tool.
    Diff(Diff),
    /// Um terminal do agente, mostrado pelo id.
    Terminal { terminal_id: TerminalId },
    /// Um subagente, pela sessão dele.
    Subagent { session_id: SessionId },
}

/// As mudanças de arquivo de uma tool call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diff {
    pub changes: Vec<DiffChange>,
    /// O patch no formato `--patch` do git, com caminhos absolutos.
    pub patch: Option<String>,
}

/// Uma mudança de arquivo, com caminhos absolutos.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum DiffChange {
    Add { path: String },
    Delete { path: String },
    Modify { path: String },
    Move { old_path: String, path: String },
    Copy { old_path: String, path: String },
}

/// Um terminal do agente, chaveado pelo `terminalId`. O Trama só mostra a saída.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalTerminal {
    pub terminal_id: TerminalId,
    /// O comando que roda.
    pub command: Option<String>,
    /// O diretório absoluto em que o comando roda.
    pub cwd: Option<PathBuf>,
    /// A saída, em bytes como o terminal escreveu. Fica gravada em base64.
    #[serde(with = "base64_bytes")]
    pub output: Vec<u8>,
    /// Como o comando terminou; enquanto não há, o terminal segue aberto.
    pub exit_status: Option<TerminalExit>,
    /// O tamanho com que o comando roda.
    pub size: Option<TerminalSize>,
}

impl ExternalTerminal {
    /// Um terminal sem nada conhecido ainda.
    pub fn new(terminal_id: impl Into<TerminalId>) -> Self {
        Self {
            terminal_id: terminal_id.into(),
            command: None,
            cwd: None,
            output: Vec::new(),
            exit_status: None,
            size: None,
        }
    }
}

/// Como um terminal terminou. Os dois campos podem faltar e o terminal ainda ter terminado.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalExit {
    pub exit_code: Option<i64>,
    /// O sinal que matou o comando.
    pub signal: Option<String>,
}

/// O tamanho de um terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSize {
    pub cols: u16,
    pub rows: u16,
}

/// Um plano do agente, chaveado pelo id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub plan_id: String,
    #[serde(flatten)]
    pub content: PlanContent,
}

/// As duas formas de plano, preservando o payload dos planos em itens já gravados.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PlanContent {
    Markdown {
        markdown: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<std::path::PathBuf>,
    },
    Items {
        entries: Vec<PlanEntry>,
    },
}

impl PlanContent {
    pub(crate) const fn is_empty(&self) -> bool {
        match self {
            Self::Markdown { markdown, .. } => markdown.is_empty(),
            Self::Items { entries } => entries.is_empty(),
        }
    }
}

/// Um passo do plano.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanEntry {
    /// O que o passo faz.
    pub content: String,
    pub priority: PlanPriority,
    pub status: PlanStatus,
}

/// A prioridade de um passo do plano.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanPriority {
    High,
    Medium,
    Low,
}

/// Em que pé está um passo do plano.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Pending,
    InProgress,
    Completed,
    Cancelled,
}

/// Um aviso do agente.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    pub severity: NoticeSeverity,
    pub title: String,
    pub description: Option<String>,
}

/// A severidade de um aviso.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeSeverity {
    Info,
    Warning,
    Error,
}

/// Uma compactação do contexto da sessão, chaveada pelo id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Compaction {
    pub compaction_id: String,
    pub status: CompactionStatus,
    /// O resumo que fica no lugar do contexto compactado.
    pub summary: Vec<ExternalContent>,
    /// Por que a compactação falhou.
    pub error: Option<String>,
}

/// Em que pé está uma compactação.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactionStatus {
    #[default]
    InProgress,
    Completed,
    Failed,
    Cancelled,
}

/// Um subagente: uma sessão filha da sessão do turno, chaveada pelo id dela.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subagent {
    pub session_id: SessionId,
    pub title: Option<String>,
    pub description: Option<String>,
    /// O que a sessão do subagente está fazendo.
    pub state: Option<SessionState>,
    /// O diretório absoluto em que o subagente trabalha.
    pub cwd: Option<PathBuf>,
    /// Os outros diretórios absolutos do subagente.
    pub additional_directories: Vec<PathBuf>,
}

impl Subagent {
    /// Um subagente sem nada conhecido ainda.
    pub fn new(session_id: impl Into<SessionId>) -> Self {
        Self {
            session_id: session_id.into(),
            title: None,
            description: None,
            state: None,
            cwd: None,
            additional_directories: Vec::new(),
        }
    }
}

/// O que uma sessão do agente está fazendo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Running,
    Idle,
    Stopped,
    Failed,
    /// Esperando uma resposta da pessoa, como uma permissão.
    RequiresAction,
    Unknown,
}

/// Uma mensagem entre sessões, chaveada pelo id dela na sessão do turno.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMessage {
    pub message_id: String,
    pub sender_session_id: Option<SessionId>,
    pub recipient_session_id: Option<SessionId>,
    pub content: Vec<ExternalContent>,
}

impl SessionMessage {
    /// Uma mensagem sem nada conhecido ainda.
    pub fn new(message_id: impl Into<String>) -> Self {
        Self {
            message_id: message_id.into(),
            sender_session_id: None,
            recipient_session_id: None,
            content: Vec::new(),
        }
    }
}

/// O estado da sessão do agente, com o mais recente que ele mandou de cada coisa.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ExternalSession {
    /// O título da sessão.
    pub title: Option<String>,
    /// O uso do contexto.
    pub usage: Option<ContextUsage>,
    /// Os comandos que o agente aceita.
    pub commands: Vec<Command>,
    /// As opções de configuração da sessão, como modo e modelo.
    pub config_options: Vec<ConfigOption>,
    /// O trabalho que segue em background.
    pub background: Vec<BackgroundWork>,
}

/// O uso do contexto da sessão, em tokens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextUsage {
    /// Os tokens em uso.
    pub used: u64,
    /// O tamanho do contexto.
    pub size: u64,
    /// O custo acumulado da sessão.
    pub cost: Option<Cost>,
}

/// Um valor em dinheiro.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cost {
    /// O valor, como o agente mandou.
    pub amount: serde_json::Number,
    /// O código ISO 4217 da moeda.
    pub currency: String,
}

/// Um comando que o agente aceita no prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    pub name: String,
    pub description: String,
    /// A dica do texto que vem depois do comando, quando ele recebe texto.
    pub input_hint: Option<String>,
}

/// Uma opção de configuração da sessão.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigOption {
    pub config_id: String,
    pub name: String,
    pub description: Option<String>,
    pub category: Option<ConfigCategory>,
    pub value: ConfigValue,
}

/// Para que serve uma opção de configuração.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigCategory {
    Mode,
    Model,
    ModelConfig,
    ThoughtLevel,
}

/// O valor atual de uma opção e o que ela aceita.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConfigValue {
    /// Uma escolha numa lista.
    Select {
        current_value: String,
        choices: ConfigChoices,
    },
    /// Ligado ou desligado.
    Boolean { current_value: bool },
}

/// As escolhas de uma opção, soltas ou em grupos.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigChoices {
    Ungrouped(Vec<ConfigChoice>),
    Grouped(Vec<ConfigGroup>),
}

/// Um grupo de escolhas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigGroup {
    pub group_id: String,
    pub name: String,
    pub choices: Vec<ConfigChoice>,
}

/// Uma escolha de uma opção.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigChoice {
    /// O valor que vai para o agente.
    pub value: String,
    pub name: String,
    pub description: Option<String>,
}

/// Trabalho do agente que segue em background.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "work", rename_all = "snake_case")]
pub enum BackgroundWork {
    Terminal { terminal_id: TerminalId },
    ToolCall { tool_call_id: ToolCallId },
    Subagent { session_id: SessionId },
}

/// Bytes gravados como texto base64 no JSON.
mod base64_bytes {
    use base64::prelude::{BASE64_STANDARD, Engine as _};
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    pub(super) fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&BASE64_STANDARD.encode(bytes))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        BASE64_STANDARD.decode(text).map_err(D::Error::custom)
    }
}
