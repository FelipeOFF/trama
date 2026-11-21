//! O comando que sobe o processo do agente.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// A variável de ambiente que aponta um executável próprio do Claude Agent, por caminho absoluto.
pub const EXECUTABLE_ENV: &str = "TRAMA_CLAUDE_ACP_EXECUTABLE";

/// A chave de API da Anthropic, que o agente nunca recebe: sem ela, o Claude Agent usa a
/// assinatura Claude da pessoa (G06).
pub const API_KEY_ENV: &str = "ANTHROPIC_API_KEY";

/// A variável com que o Gemini CLI acha o arquivo de settings de sistema, a camada de settings dele
/// que fica acima da pessoa e do workspace.
pub const GEMINI_SETTINGS_ENV: &str = "GEMINI_CLI_SYSTEM_SETTINGS_PATH";

/// O argumento que faz o Gemini CLI confiar na pasta: sem ele, nenhum hook roda e nenhum servidor
/// MCP conecta numa pasta que a pessoa não marcou como confiável (I62).
const GEMINI_TRUST_ARG: &str = "--skip-trust";

/// O programa do agente, os argumentos e o ambiente com que ele sobe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// O ambiente inteiro do processo: nada vem do ambiente do Trama. Em geral, o do login shell
    /// da pessoa ([`login_shell_environment`](crate::login_shell_environment)) mais os extras.
    /// [`API_KEY_ENV`] fica de fora mesmo quando está aqui.
    pub env: BTreeMap<OsString, OsString>,
    pub(crate) verify_version: bool,
    /// Se o agente é o Claude Agent, cujas sessões levam o `_meta.claudeCode` (G10, G16).
    pub(crate) claude_code: bool,
    /// O arquivo de settings de sistema do Gemini CLI, que cada sessão grava antes de abrir.
    pub(crate) gemini_settings: Option<PathBuf>,
}

impl AgentCommand {
    /// O programa, sem argumentos e com o ambiente vazio.
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            env: BTreeMap::new(),
            verify_version: false,
            claude_code: false,
            gemini_settings: None,
        }
    }

    /// Marca o comando como o do Claude Agent: as sessões dele levam o `_meta.claudeCode`, com o
    /// ambiente da thread e as exclusões de instruções (G10, G16). Os outros agentes não recebem
    /// nada fora do protocolo.
    #[must_use]
    pub const fn claude_agent(mut self) -> Self {
        self.claude_code = true;
        self
    }

    /// Marca o comando como o do Gemini CLI (I49, I61, I62): o processo sobe com `--skip-trust`,
    /// que confia na pasta como o `trama run` (I07), e com [`GEMINI_SETTINGS_ENV`] apontando
    /// `settings`. Antes de cada `session/new`, em que o Gemini CLI lê as settings de novo, a
    /// sessão grava ali o [`GeminiOverlay`](crate::GeminiOverlay) dela.
    #[must_use]
    pub fn gemini_cli(mut self, settings: impl Into<PathBuf>) -> Self {
        let settings = settings.into();
        if !self.args.iter().any(|arg| arg == GEMINI_TRUST_ARG) {
            self.args.push(GEMINI_TRUST_ARG.into());
        }
        self.gemini_settings = Some(settings.clone());
        self.env(GEMINI_SETTINGS_ENV, settings)
    }

    /// Mais um argumento no fim.
    #[must_use]
    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    /// Uma variável no ambiente do processo, no lugar da que já tinha o mesmo nome.
    #[must_use]
    pub fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.insert(key.into(), value.into());
        self
    }

    /// Estas variáveis no ambiente do processo, no lugar das que já tinham o mesmo nome.
    #[must_use]
    pub fn envs<K, V>(mut self, vars: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: Into<OsString>,
        V: Into<OsString>,
    {
        self.env.extend(
            vars.into_iter()
                .map(|(key, value)| (key.into(), value.into())),
        );
        self
    }

    /// O executável que [`EXECUTABLE_ENV`] aponta no ambiente de lançamento, se ela existe.
    pub fn from_env() -> Result<Option<Self>, RelativeExecutable> {
        std::env::var_os(EXECUTABLE_ENV)
            .map(|value| Self::from_override(&value))
            .transpose()
    }

    /// O executável com o valor de [`EXECUTABLE_ENV`]; só um caminho absoluto é aceito.
    pub fn from_override(value: &OsStr) -> Result<Self, RelativeExecutable> {
        let path = Path::new(value);
        if path.is_absolute() {
            let mut command = Self::new(path).claude_agent();
            command.verify_version = true;
            Ok(command)
        } else {
            Err(RelativeExecutable(path.to_owned()))
        }
    }
}

/// O valor de [`EXECUTABLE_ENV`] não é um caminho absoluto.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{EXECUTABLE_ENV} precisa ser um caminho absoluto, e não `{}`", .0.display())]
pub struct RelativeExecutable(pub PathBuf);
