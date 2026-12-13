use std::io;
use std::path::PathBuf;

use trama_acp::RelativeExecutable;
use trama_core::ThreadId;
use trama_db::DbError;
use trama_llm::credentials::CredentialError;

use crate::SettingsError;

/// Erros do runtime.
#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    /// Nem `TRAMA_HOME` nem a pasta home dizem onde fica a instância.
    #[error("não foi possível achar o diretório da instância do Trama: defina TRAMA_HOME ou HOME")]
    NoHome,
    /// O diretório da instância não pôde ser criado.
    #[error("não foi possível criar o diretório da instância {}: {source}", path.display())]
    InstanceDir { path: PathBuf, source: io::Error },
    /// O arquivo de settings da pasta gerenciada do workspace virtual não pôde ser gravado.
    #[error("não foi possível gravar as settings do workspace virtual em {}: {source}", path.display())]
    WorkspaceSettings { path: PathBuf, source: io::Error },
    /// A thread dona do banco não pôde ser iniciada.
    #[error("não foi possível iniciar a thread do banco: {0}")]
    DbThread(io::Error),
    /// O banco recusou a operação.
    #[error(transparent)]
    Db(#[from] DbError),
    /// O checkout isolado da thread não pôde ser criado, recolhido ou mexido (#129).
    #[error("o checkout isolado da thread {thread} não mudou: {reason}")]
    IsolationRefused { thread: ThreadId, reason: String },
    /// The thread has no project (#155): it works in a folder of the instance, with nothing to
    /// isolate or merge.
    #[error("thread {thread} has no project, so it has no checkout to isolate or merge")]
    WithoutProject { thread: ThreadId },
    /// Review forks can start from a top-level thread or a plain fork.
    #[error("thread {thread} cannot start a review")]
    ReviewUnavailable { thread: ThreadId },
    /// The fork was not made (L43): its own copy of the checkout could not be created, and a fork
    /// never shares the checkout of the thread it came from.
    #[error(
        "thread {thread} was not forked: the fork's isolated checkout was not created ({reason})"
    )]
    ForkNotIsolated { thread: ThreadId, reason: String },
    /// A native subagent was refused before its thread was made (#184), as a profile that does
    /// not exist or a model selector that is not one; the reason goes to the model as it is.
    #[error("the subthread was not created: {reason}")]
    SubagentRefused { reason: String },
    /// The native subagents running in the instance fill a limit (L104), so the child waits in
    /// the queue for a slot.
    #[error("the subagent limits leave no slot for the subthread now")]
    SubagentSlotsFull,
    /// The scheduler read a task that another runtime has already handled.
    #[error("the subthread's first task has already been handled")]
    SubagentTaskTaken,
    /// The thread's changes, or the branches of one of its projects, could not be read (#206).
    #[error("the thread's changes could not be read: {0}")]
    Changes(String),
    /// The Merge button asked for a skill that is not a land skill of the thread's checkout.
    #[error(
        "`{name}` is not a merge skill of this thread: its frontmatter needs `metadata: {{ trama-action: land }}`"
    )]
    MergeSkillNotFound { name: String },
    /// Project skill discovery was incomplete, so the built-in skill cannot be chosen yet.
    #[error("Could not finish checking the project's merge skills. Try again.")]
    MergeSkillDiscovery,
    /// A land skill appeared after the Merge menu offered the built-in one.
    #[error("The available merge skills changed. Choose Merge again to select a skill.")]
    MergeSkillsChanged,
    /// The view could not write its changes before sending.
    #[error("Não foi possível gravar os comentários pendentes. Tente enviar de novo.")]
    PendingCommentWrite,
    /// The prompt was recorded before setup failed. Restoring it as a draft would duplicate it.
    #[error("A mensagem foi gravada, mas o envio encontrou um erro: {0}")]
    PromptRecorded(#[source] Box<Self>),
    /// The fork is ready, but its first prompt was refused.
    #[error("the fork {fork} was created, but its first prompt failed: {source}")]
    ForkPrompt {
        fork: ThreadId,
        source: Box<Self>,
        retry_text: Option<String>,
    },
    /// An asset of the thread, such as an image the person sent (L40), was not saved or read.
    #[error("the asset {asset:?} of thread {thread} was not saved or read: {reason}")]
    Asset {
        thread: ThreadId,
        asset: String,
        reason: String,
    },
    /// The thread's title was not generated again ("Regenerate Title", #143).
    #[error("o título da thread {thread} não foi gerado: {reason}")]
    TitleNotGenerated { thread: ThreadId, reason: String },
    /// The summary of a turn of the thread was not generated (#171).
    #[error("o turno da thread {thread} não foi resumido: {reason}")]
    TurnNotSummarized { thread: ThreadId, reason: String },
    /// The command palette's question was not answered (#178); the reason is for the person.
    #[error("{reason}")]
    PaletteNotAnswered { reason: String },
    /// A project was not cloned or fetched (#216): git's message, which the dialog offers to copy.
    #[error("{reason}")]
    ProjectNotCloned { reason: String },
    /// The model did not tag the thread ("Auto-tag Thread", #145).
    #[error("Could not auto-tag this thread: {reason}.")]
    TagsNotApplied { thread: ThreadId, reason: String },
    /// A thread não trabalha num checkout isolado.
    #[error("a thread {thread} não tem checkout isolado")]
    NotIsolated { thread: ThreadId },
    /// A thread tem trabalho não mesclado, que apagar descartaria (K13).
    #[error(
        "a thread {thread} tem trabalho que não chegou à pasta original, e apagá-la o \
         descartaria:{}\nmescle com `trama thread merge` ou apague com --discard",
        listed(lost)
    )]
    UnmergedWork {
        thread: ThreadId,
        lost: Vec<String>,
        /// The fingerprint of the work listed, which [`crate::Runtime::delete_thread_seen`] takes
        /// as the confirmation.
        seal: crate::isolation::UnmergedSeal,
    },
    /// A thread importada de outro app não continua no Trama (#194), com o motivo dela.
    #[error("a thread {thread} é somente leitura: {reason}")]
    ImportedReadOnly { thread: ThreadId, reason: String },
    /// A thread está arquivada e não aceita prompt até ser desarquivada (D10).
    #[error("a thread {thread} está arquivada e não aceita prompt até ser desarquivada")]
    ThreadArchived { thread: ThreadId },
    /// O caminho registrado do checkout da thread não existe mais (D05).
    #[error(
        "a thread {thread} não aceita prompt: o checkout dela não existe mais em {}; abra o \
         checkout no caminho novo",
        root.display()
    )]
    CheckoutUnavailable { thread: ThreadId, root: PathBuf },
    /// As credenciais guardadas não puderam ser lidas ou gravadas.
    #[error(transparent)]
    Credentials(#[from] CredentialError),
    /// The agent offers no login in a terminal, so its "Sign In" has nothing to run (L194).
    #[error("{name} does not offer a sign-in in a terminal.")]
    NoTerminalSignIn { name: String },
    /// The agent did not start to tell its sign-in (L194), with why.
    #[error("{name} couldn't start: {reason}")]
    SignInNotStarted { name: String, reason: String },
    /// The key given to a provider is blank (#228), as the reference's "Enter an API key.".
    #[error("Enter an API key.")]
    EmptyApiKey,
    /// O agente externo não subiu, não instalou ou não atendeu o pedido.
    #[error(transparent)]
    Agent(#[from] trama_acp::Error),
    /// `TRAMA_CLAUDE_ACP_EXECUTABLE` não aponta um caminho absoluto.
    #[error(transparent)]
    AgentExecutable(#[from] RelativeExecutable),
    /// O runtime parou antes de terminar a operação, como a thread do banco que caiu.
    /// The shell of an interactive terminal did not start (#146).
    #[error("the terminal of thread {thread} could not start: {reason}")]
    TerminalNotStarted { thread: ThreadId, reason: String },

    #[error("o runtime parou antes de terminar a operação")]
    Stopped,
    /// The Trama app refused or failed what it was asked over its socket (#139), or went away
    /// before the end; the text is the app's.
    #[error("{message}")]
    App {
        message: String,
        kind: crate::ipc::ErrorKind,
    },
    /// As settings da instância ou do workspace não puderam ser lidas.
    #[error(transparent)]
    Settings(#[from] SettingsError),
    /// O arquivo de settings não pôde ser gravado, com o motivo.
    #[error("{reason}")]
    SettingsNotSaved { reason: String },
    /// O provider não é um da M3a, um agente conhecido, um servidor local de modelos confirmado,
    /// um custom das settings nem um agente declarado nelas.
    #[error(
        "o provider `{provider}` não existe: use anthropic, openai, chatgpt, google, grok, \
         copilot, openrouter, opencode, opencode-go, um agente conhecido (claude-agent, codex-acp, \
         gemini, antigravity-acp, kimi-code, grok-build), um servidor local de modelos confirmado (ollama, \
         lm-studio), um provider custom das settings ou um agente declarado em `agents.<id>`"
    )]
    UnknownProvider { provider: String },
    /// Um hook `UserPromptSubmit` recusou o prompt, que não foi gravado nem entrou na fila
    /// (I24 do grill do M4b).
    #[error("{}", blocked(reason))]
    PromptBlocked {
        /// O motivo dos hooks que recusaram, um por linha; vazio quando nenhum disse por quê.
        reason: String,
    },
    /// "Compact Now" did not compact the thread (#151).
    #[error(transparent)]
    CompactNow(#[from] crate::compaction::CompactNowRefusal),
    /// O modelo não está no catálogo do provider.
    #[error("o modelo `{model}` não está no catálogo do provider `{provider}`")]
    UnknownModel { provider: String, model: String },
    /// The turn's agent is off (L176): its switch, `agents.<id>.enabled`, is not on, and the
    /// Trama neither starts nor installs it.
    #[error("{}", crate::agents::off_message(name))]
    AgentOff {
        /// The agent's id, as `codex-acp`.
        id: String,
        /// The name to show: the registry's name of a known agent, the id of a declared one.
        name: String,
    },
    /// Um hook `UserPromptExpansion` recusou expandir o `/nome` do prompt, ou pediu para parar,
    /// e nada foi gravado.
    #[error(
        "um hook UserPromptExpansion recusou o `/{command}`, e o prompt não foi enviado{}",
        because(.reason)
    )]
    ExpansionRefused {
        command: String,
        /// O motivo do hook; vazio quando ele não disse.
        reason: String,
    },
    /// O `/servidor:prompt` do começo do prompt não expandiu o prompt MCP, e nada foi gravado
    /// (I36): falta um argumento obrigatório, ou o servidor não está disponível ou recusou o
    /// prompt.
    #[error("o `/{command}` não expandiu o prompt MCP, e o prompt não foi enviado: {reason}")]
    McpPromptRefused { command: String, reason: String },
    /// O prompt cita um resource MCP (`@servidor:uri`) que não pôde ser lido, e nada foi gravado
    /// (I39).
    #[error(
        "o prompt cita o resource `{uri}` do servidor MCP `{server}`, que não pôde ser anexado: \
         {reason}"
    )]
    ResourceRefused {
        server: String,
        uri: String,
        reason: String,
    },
    /// Um `@x` do prompt é o final de caminho de mais de um arquivo do checkout (J32), e nada foi
    /// gravado. Os candidatos são os cinco melhores pela ordem do fuzzy.
    #[error(
        "o `@{reference}` do prompt corresponde a mais de um arquivo do checkout, e o prompt não \
         foi enviado; cite o caminho inteiro de um deles:{}",
        listed(candidates)
    )]
    AmbiguousReference {
        reference: String,
        candidates: Vec<String>,
    },
    /// Um `@env:x` do prompt cita um ambiente que não está cadastrado (J32), e nada foi gravado.
    #[error(
        "o prompt cita o ambiente `@env:{name}`, que não está cadastrado, e o prompt não foi \
         enviado; veja `trama env list`"
    )]
    UnknownEnvironmentReference { name: String },
    /// Um `@file:x` do prompt não é nem termina um caminho de arquivo do checkout (J32), e nada foi
    /// gravado.
    #[error(
        "o prompt cita o arquivo `@file:{path}`, mas nenhum arquivo do checkout é `{path}` nem \
         termina em `{path}`, e o prompt não foi enviado"
    )]
    UnmatchedFileReference { path: String },
    /// O `trama mcp` não pôde gravar ou tirar um servidor das settings (I44): a declaração não
    /// vale, o nome já está no arquivo, não está nele ou o diretório não está num workspace.
    #[error("{0}")]
    McpServers(String),
    /// Nenhum servidor MCP do diretório tem o nome.
    #[error("não há servidor MCP `{name}` no diretório atual; veja `trama mcp list`")]
    UnknownMcpServer { name: String },
    /// O `trama secret allow` não liberou o segredo: o diretório não está num workspace, ou as
    /// settings da instância não valem ou não puderam ser gravadas.
    #[error("{0}")]
    SecretRelease(String),
    /// O `trama env` não gravou o ambiente: o diretório não está num workspace, ou o arquivo não
    /// vale ou não pôde ser gravado.
    #[error("{0}")]
    Environments(String),
    /// As settings do diretório não declaram um ambiente com o nome.
    #[error("não há ambiente `{name}` nas settings do diretório atual; veja `trama env list`")]
    UnknownEnvironment { name: String },
    /// A conexão com um ambiente, o envio do `trama-remote` ou a sessão com ele falhou.
    #[error(transparent)]
    Connection(#[from] trama_environments::Error),
    /// A conferência antes do turno recusou um ambiente citado (R07, R20, J27): o caminho do
    /// checkout remoto, o remote ou o HEAD de um repositório.
    #[error("o ambiente `{name}` não passou na conferência antes do turno: {reason}")]
    EnvironmentCheck { name: String, reason: String },
    /// Um ambiente `wsl` fora do Windows (R10).
    #[error("o ambiente `{name}` é do tipo `wsl`, que só vale com o Trama no Windows")]
    WslEnvironment { name: String },
}

/// O motivo depois de dois-pontos, quando há um.
fn because(reason: &str) -> String {
    if reason.is_empty() {
        String::new()
    } else {
        format!(": {reason}")
    }
}

/// Os candidatos de uma referência ambígua, um por linha.
fn listed(candidates: &[String]) -> String {
    candidates
        .iter()
        .fold(String::new(), |mut text, candidate| {
            text.push_str("\n  ");
            text.push_str(candidate);
            text
        })
}

/// A mensagem de um prompt recusado por um hook.
fn blocked(reason: &str) -> String {
    const REFUSED: &str = "um hook UserPromptSubmit recusou o prompt, que não foi enviado";
    match reason.trim() {
        "" => REFUSED.to_owned(),
        reason => format!("{REFUSED}: {reason}"),
    }
}

impl RuntimeError {
    /// Se o erro é de uso: um provider, um modelo ou um resource citado que não existe, uma
    /// referência `@` ambígua ou forçada sem correspondência, um prompt MCP que não expandiu,
    /// settings que não valem ou um segredo liberado fora de um workspace.
    pub const fn is_usage(&self) -> bool {
        matches!(
            self,
            Self::UnknownProvider { .. }
                | Self::UnknownModel { .. }
                | Self::AgentOff { .. }
                | Self::EmptyApiKey
                | Self::ResourceRefused { .. }
                | Self::AmbiguousReference { .. }
                | Self::UnknownEnvironmentReference { .. }
                | Self::UnmatchedFileReference { .. }
                | Self::McpPromptRefused { .. }
                | Self::McpServers(_)
                | Self::UnknownMcpServer { .. }
                | Self::SecretRelease(_)
                | Self::Environments(_)
                | Self::UnknownEnvironment { .. }
                | Self::Settings(SettingsError::Malformed { .. } | SettingsError::Invalid { .. })
                | Self::App {
                    kind: crate::ipc::ErrorKind::Usage,
                    ..
                }
        )
    }
}
