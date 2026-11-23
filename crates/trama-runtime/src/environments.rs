//! Os ambientes remotos nas settings (R01, R03, R10, R11, R17 e J46): um lugar nomeado onde as
//! tools de um turno podem rodar, declarado em `environments.<nome>` da instância ou do workspace.
//!
//! Os dois arquivos se mesclam campo a campo, e os campos obrigatórios de cada tipo são
//! conferidos nas settings mescladas: um ambiente declarado no workspace pode ter só o `paths` no
//! arquivo da instância, o único que aceita o `paths`. Uma entrada só com o `paths` não declara um
//! ambiente. Um `${NOME}` no `env` de um ambiente resolve só no cofre, sem olhar o ambiente do
//! processo (J29), e, no arquivo do workspace, só liberado para ele (I55).
//!
//! A conexão com cada ambiente fica em [`connection`]: aqui a definição é só lida e gravada.

mod acp;
mod connection;
mod files;
mod preflight;
mod server;
mod turn;

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use trama_core::Timestamp;

use crate::runtime::Inner;
use crate::secrets::{self, Expanded, Reach, SecretName, Workspace, expansion};
use crate::{Runtime, RuntimeError, Settings, SettingsError, SettingsScope};

pub(crate) use acp::prompt as acp_prompt;
pub use connection::{
    ASKPASS_VAR, Acceptance, Connection, HostKeyCheck, REMOTE_VERSION, Remotes, STATE_DIR, Tested,
    stored_password,
};
pub use files::RemovedEnvironment;
pub use preflight::Preflight;
pub use server::{SERVER_NAME, SERVER_SUBCOMMAND};
pub use trama_environments::{HostKey, Platform};
pub use trama_llm::credentials::EnvironmentSecret;
pub use turn::{
    EnvironmentFileMatch, PARAMETER, PATCH_LINE, Placement, TurnEnvironments, without_environment,
};
pub(crate) use turn::{after_compaction, opened, record, record_queued};

/// A seção das settings com os ambientes, `environments.<nome>`.
pub const SECTION: &str = "environments";

/// Os nomes que não valem para um ambiente: os tipos da referência `@` (R13, J49).
pub const RESERVED: [&str; 3] = [LOCAL_MACHINE, "env", "file"];

/// O campo com o caminho do checkout de cada workspace, que só vale na instância (J46).
const PATHS: &str = "paths";

/// O padrão de `connection_persist`.
const CONNECTION_PERSIST: &str = "10m";

/// O padrão de `login_timeout`.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(30);

/// O padrão de `connect_timeout`.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// O padrão de `keepalive_interval`.
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);

/// O padrão de `file_index_refresh`.
const FILE_INDEX_REFRESH: Duration = Duration::from_secs(5 * 60);

/// O padrão de `docker_command`.
const DOCKER_COMMAND: &str = "docker";

/// O nome de um ambiente: letras ASCII, dígitos, `_` e `-`, fora os reservados.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EnvironmentName(String);

/// Um nome que não vale para um ambiente.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidEnvironmentName {
    #[error("o nome `{0}` não vale para um ambiente: use só letras, dígitos, `_` e `-`")]
    Characters(String),
    #[error("o nome `{0}` é reservado: `localmachine`, `env` e `file` não valem para um ambiente")]
    Reserved(String),
}

impl FromStr for EnvironmentName {
    type Err = InvalidEnvironmentName;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        let valid = |character: char| character.is_ascii_alphanumeric() || "_-".contains(character);
        if name.is_empty() || !name.chars().all(valid) {
            return Err(InvalidEnvironmentName::Characters(name.to_owned()));
        }
        if RESERVED.contains(&name) {
            return Err(InvalidEnvironmentName::Reserved(name.to_owned()));
        }
        Ok(Self(name.to_owned()))
    }
}

impl EnvironmentName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for EnvironmentName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// O tipo de um ambiente (R03, R10, R11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvironmentKind {
    Ssh,
    Docker,
    Devcontainer,
    Wsl,
}

impl EnvironmentKind {
    /// O nome do tipo, como nas settings.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Ssh => "ssh",
            Self::Docker => "docker",
            Self::Devcontainer => "devcontainer",
            Self::Wsl => "wsl",
        }
    }
}

/// Onde o ambiente fica, pelo tipo dele.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Location {
    /// Um destino SSH, como `usuario@host` ou um alias do `~/.ssh/config`.
    Ssh { destination: String },
    /// Um container que já está rodando, alcançado pela CLI compatível com o Docker.
    Docker { container: String, command: String },
    /// A pasta de um devcontainer.
    Devcontainer { path: String },
    /// O WSL, que só vale com o Trama no Windows (R10).
    Wsl,
}

impl Location {
    /// O tipo do ambiente.
    pub const fn kind(&self) -> EnvironmentKind {
        match self {
            Self::Ssh { .. } => EnvironmentKind::Ssh,
            Self::Docker { .. } => EnvironmentKind::Docker,
            Self::Devcontainer { .. } => EnvironmentKind::Devcontainer,
            Self::Wsl => EnvironmentKind::Wsl,
        }
    }

    /// O destino SSH, o container ou a pasta do devcontainer.
    pub fn target(&self) -> Option<&str> {
        match self {
            Self::Ssh { destination } => Some(destination),
            Self::Docker { container, .. } => Some(container),
            Self::Devcontainer { path } => Some(path),
            Self::Wsl => None,
        }
    }
}

/// Um ambiente declarado nas settings, com o estado que o banco guarda dele.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Environment {
    pub name: EnvironmentName,
    pub location: Location,
    /// As variáveis do ambiente, com cada `${NOME}` resolvido no cofre.
    pub env: BTreeMap<String, String>,
    /// Quanto a conexão mestra fica aberta depois do último uso, como `10m`; `0` a fecha quando o
    /// processo do Trama termina.
    pub connection_persist: String,
    /// Quanto o shell de login do ambiente SSH tem para imprimir o ambiente dos comandos.
    pub login_timeout: Duration,
    /// Em quanto tempo uma conexão SSH com um host que não responde falha.
    pub connect_timeout: Duration,
    /// De quanto em quanto tempo a mestra SSH confere que o host ainda responde.
    pub keepalive_interval: Duration,
    /// Por quanto tempo o índice dos caminhos do checkout no ambiente vale antes de ser refeito.
    pub file_index_refresh: Duration,
    /// O caminho do checkout do workspace atual no ambiente, quando há um.
    pub path: Option<String>,
    /// O arquivo de settings da camada mais forte que declara o ambiente.
    pub file: Option<PathBuf>,
    /// A chave do host aceita, numa linha do `known_hosts`.
    pub host_key: Option<String>,
    /// Quando o último teste rodou.
    pub last_tested_at: Option<Timestamp>,
}

impl fmt::Debug for Environment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Os valores do `env` podem ser segredos do cofre.
        let env: Vec<&String> = self.env.keys().collect();
        f.debug_struct("Environment")
            .field("name", &self.name)
            .field("location", &self.location)
            .field("env", &env)
            .field("connection_persist", &self.connection_persist)
            .field("login_timeout", &self.login_timeout)
            .field("connect_timeout", &self.connect_timeout)
            .field("keepalive_interval", &self.keepalive_interval)
            .field("file_index_refresh", &self.file_index_refresh)
            .field("path", &self.path)
            .field("file", &self.file)
            .field("host_key", &self.host_key)
            .field("last_tested_at", &self.last_tested_at)
            .finish()
    }
}

/// Os ambientes declarados para um diretório, em ordem de nome, e os avisos deles.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Environments {
    pub environments: Vec<Environment>,
    /// O que vale e merece aviso: um `wsl` fora do Windows e um `${NOME}` que ficou vazio.
    pub warnings: Vec<String>,
}

impl Environments {
    /// O ambiente com este nome.
    pub fn named(&self, name: &str) -> Option<&Environment> {
        self.environments
            .iter()
            .find(|environment| environment.name.as_str() == name)
    }
}

/// O nome do ambiente da máquina local, que vale sem cadastro (R09).
pub const LOCAL_MACHINE: &str = "localmachine";

/// Um ambiente onde as tools de um turno podem rodar: a máquina local ou um ambiente cadastrado.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TurnEnvironment {
    /// O `@localmachine`, a máquina onde o Trama roda.
    Local,
    /// Um ambiente cadastrado nas settings.
    Named(EnvironmentName),
}

impl TurnEnvironment {
    /// O nome do ambiente, como na referência `@`.
    pub fn name(&self) -> &str {
        match self {
            Self::Local => LOCAL_MACHINE,
            Self::Named(name) => name.as_str(),
        }
    }
}

impl fmt::Display for TurnEnvironment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// O que um ambiente declara nas settings mescladas.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Declaration {
    kind: Option<EnvironmentKind>,
    destination: Option<String>,
    container: Option<String>,
    docker_command: Option<String>,
    devcontainer_path: Option<String>,
    env: BTreeMap<String, String>,
    paths: BTreeMap<String, String>,
    connection_persist: Option<String>,
    login_timeout: Option<String>,
    connect_timeout: Option<String>,
    keepalive_interval: Option<String>,
    file_index_refresh: Option<String>,
}

/// Os nomes dos ambientes que as settings declaram: os que têm algum campo além do `paths`.
pub(crate) fn declared(settings: &Settings) -> Vec<String> {
    settings
        .keys(SECTION)
        .into_iter()
        .filter(|name| match settings.get_at::<Value>(&[SECTION, name]) {
            Ok(Some(Value::Object(fields))) => fields.keys().any(|field| field != PATHS),
            _ => false,
        })
        .collect()
}

/// Os problemas dos ambientes declarados nas settings mescladas: o tipo ou o campo obrigatório
/// dele que falta, com o arquivo que declara o ambiente.
pub(crate) fn problems(settings: &Settings) -> Vec<SettingsError> {
    declared(settings)
        .iter()
        .filter_map(|name| read(settings, name).err())
        .collect()
}

/// O ambiente `name` das settings mescladas, ou o problema dele.
fn read(
    settings: &Settings,
    name: &str,
) -> Result<(EnvironmentName, Location, Declaration), SettingsError> {
    let path = [SECTION, name];
    let file = settings.origin(&path);
    let invalid = |field: &str, message: String| {
        SettingsError::invalid(&format!("{SECTION}.{name}.{field}"), file, message)
    };
    let parsed = name
        .parse::<EnvironmentName>()
        .map_err(|error| SettingsError::invalid(&path.join("."), file, error.to_string()))?;
    let declaration: Declaration = settings.get_at(&path)?.unwrap_or_default();
    let required = |field: &str, value: &Option<String>, what: &str, kind: &str| {
        value.clone().ok_or_else(|| {
            invalid(
                field,
                format!("falta {what}, obrigatório num ambiente `{kind}`"),
            )
        })
    };
    let location = match declaration.kind {
        None => {
            return Err(invalid(
                "kind",
                "falta o tipo do ambiente: `ssh`, `docker`, `devcontainer` ou `wsl`".to_owned(),
            ));
        }
        Some(EnvironmentKind::Ssh) => Location::Ssh {
            destination: required(
                "destination",
                &declaration.destination,
                "o destino SSH",
                "ssh",
            )?,
        },
        Some(EnvironmentKind::Docker) => Location::Docker {
            container: required("container", &declaration.container, "o container", "docker")?,
            command: declaration
                .docker_command
                .clone()
                .unwrap_or_else(|| DOCKER_COMMAND.to_owned()),
        },
        Some(EnvironmentKind::Devcontainer) => Location::Devcontainer {
            path: required(
                "devcontainer_path",
                &declaration.devcontainer_path,
                "a pasta do devcontainer",
                "devcontainer",
            )?,
        },
        Some(EnvironmentKind::Wsl) => Location::Wsl,
    };
    Ok((parsed, location, declaration))
}

/// Os ambientes declarados nas settings, com o `env` resolvido no cofre, o caminho no workspace
/// e o estado do banco. Um ambiente com um problema recusa a leitura.
pub(crate) async fn environments(
    inner: &Inner,
    settings: &Settings,
    workspace: Option<&Workspace>,
) -> Result<Environments, RuntimeError> {
    let mut read_ones = Vec::new();
    for name in declared(settings) {
        read_ones.push(read(settings, &name)?);
    }
    let states = inner.db.run(|db| db.environment_states()).await?;
    let mut states: HashMap<String, (Option<String>, Option<Timestamp>)> = states
        .into_iter()
        .map(|state| (state.name, (state.host_key, state.last_tested_at)))
        .collect();
    let mut found = Environments::default();
    for (name, location, declaration) in read_ones {
        if location == Location::Wsl && !cfg!(windows) {
            found.warnings.push(format!(
                "o ambiente `{name}` é do tipo `wsl`, que só vale com o Trama no Windows"
            ));
        }
        let env = resolved(
            inner,
            settings,
            &name,
            declaration.env,
            workspace,
            &mut found,
        )
        .await;
        let path = workspace.and_then(|workspace| {
            declaration
                .paths
                .iter()
                .find(|(root, _)| {
                    secrets::names_workspace(
                        root,
                        workspace.id,
                        &workspace.root,
                        inner.home.as_deref(),
                    )
                })
                .map(|(_, path)| path.clone())
        });
        let (host_key, last_tested_at) = states.remove(name.as_str()).unwrap_or_default();
        found.environments.push(Environment {
            file: settings
                .origin(&[SECTION, name.as_str()])
                .map(Path::to_path_buf),
            name,
            location,
            env,
            connection_persist: declaration
                .connection_persist
                .unwrap_or_else(|| CONNECTION_PERSIST.to_owned()),
            login_timeout: duration(declaration.login_timeout.as_deref(), LOGIN_TIMEOUT),
            connect_timeout: duration(declaration.connect_timeout.as_deref(), CONNECT_TIMEOUT),
            keepalive_interval: duration(
                declaration.keepalive_interval.as_deref(),
                KEEPALIVE_INTERVAL,
            ),
            file_index_refresh: duration(
                declaration.file_index_refresh.as_deref(),
                FILE_INDEX_REFRESH,
            ),
            path,
            host_key,
            last_tested_at,
        });
    }
    Ok(found)
}

/// Uma duração das settings, como `30s` ou `1m30s`, com as unidades `s`, `m`, `h`, `d` e `w`; sem
/// ela, ou numa que o schema não deixaria passar, o padrão. Um valor grande demais fica no maior
/// que cabe.
fn duration(text: Option<&str>, default: Duration) -> Duration {
    let Some(text) = text else {
        return default;
    };
    let mut seconds: u64 = 0;
    let mut number: u64 = 0;
    let mut digits = false;
    for character in text.chars() {
        if let Some(digit) = character.to_digit(10) {
            number = number.saturating_mul(10).saturating_add(u64::from(digit));
            digits = true;
            continue;
        }
        let unit = match character {
            's' => 1,
            'm' => 60,
            'h' => 3_600,
            'd' => 86_400,
            'w' => 604_800,
            _ => return default,
        };
        if !digits {
            return default;
        }
        seconds = seconds.saturating_add(number.saturating_mul(unit));
        (number, digits) = (0, false);
    }
    if digits || seconds == 0 {
        return default;
    }
    Duration::from_secs(seconds)
}

/// As variáveis do ambiente com cada `${NOME}` resolvido só no cofre (J29): sem olhar o ambiente
/// do processo e, numa variável que vem do arquivo do workspace, só com o segredo liberado para
/// ele (I55). Um nome que fica vazio deixa um aviso.
async fn resolved(
    inner: &Inner,
    settings: &Settings,
    name: &EnvironmentName,
    env: BTreeMap<String, String>,
    workspace: Option<&Workspace>,
    found: &mut Environments,
) -> BTreeMap<String, String> {
    let mut resolved = BTreeMap::new();
    for (variable, text) in env {
        let origin = settings.strongest_at(&[SECTION, name.as_str(), "env", &variable]);
        let (scope, file) = origin.map_or((None, None), |(_, scope, file)| (scope, file));
        let reach = match scope {
            Some(SettingsScope::Workspace) => Reach::Workspace(workspace.cloned()),
            _ => Reach::Personal,
        };
        let place = format!(
            "da variável `{variable}` do ambiente `{name}`{}",
            file.map(|file| format!(" em {}", file.display()))
                .unwrap_or_default()
        );
        let mut values: HashMap<String, Expanded> = HashMap::new();
        for (cited, defaulted) in expansion::names(&text) {
            let Ok(secret) = cited.parse::<SecretName>() else {
                continue;
            };
            if values.contains_key(cited) {
                continue;
            }
            let value = match inner.secrets.from_vault(&secret, &reach).await {
                Ok(Expanded::Absent) if !defaulted => {
                    found.warnings.push(format!(
                        "o `${{{secret}}}` {place} ficou vazio: `{secret}` não está no cofre, e o \
                         `env` de um ambiente só lê o cofre"
                    ));
                    Expanded::Withheld
                }
                Ok(Expanded::Withheld) => {
                    found
                        .warnings
                        .push(secrets::withheld(&secret, workspace, &place));
                    Expanded::Withheld
                }
                Ok(value) => value,
                Err(error) => {
                    found
                        .warnings
                        .push(format!("o `${{{secret}}}` {place} ficou vazio: {error}"));
                    Expanded::Withheld
                }
            };
            values.insert(cited.to_owned(), value);
        }
        let value = expansion::substitute(&text, |cited| {
            values.get(cited).cloned().unwrap_or(Expanded::Absent)
        });
        resolved.insert(variable, value);
    }
    resolved
}

impl Runtime {
    /// Os ambientes que um turno num checkout deste diretório veria, sem conectar a nenhum: num
    /// workspace, os das settings dele e da instância, com o caminho do checkout do workspace;
    /// fora de um, os da instância. Um ambiente sem o tipo ou sem o campo obrigatório dele é um
    /// erro de uso.
    pub async fn environments(
        &self,
        dir: impl Into<PathBuf>,
    ) -> Result<Environments, RuntimeError> {
        let (settings, workspace) = self.environment_settings(dir).await?;
        environments(&self.inner, &settings, workspace.as_ref()).await
    }

    /// As settings que valem no diretório e o workspace dele, quando ele está num.
    async fn environment_settings(
        &self,
        dir: impl Into<PathBuf>,
    ) -> Result<(Settings, Option<Workspace>), RuntimeError> {
        let (settings, checkout) = self.checkout_settings(dir).await?;
        let workspace = match &checkout {
            Some(checkout) => secrets::workspace(&self.inner.db, checkout).await,
            None => None,
        };
        Ok((settings, workspace))
    }
}

#[cfg(test)]
mod duration_tests {
    use std::time::Duration;

    use super::duration;

    #[test]
    fn a_duration_adds_its_units_and_falls_back_to_the_default_when_it_does_not_hold() {
        let default = Duration::from_secs(7);

        assert_eq!(duration(Some("1m30s"), default), Duration::from_secs(90));
        assert_eq!(
            duration(Some("1w1d1h"), default),
            Duration::from_secs(604_800 + 86_400 + 3_600)
        );
        for broken in ["30", "s", "0s", "10x", "1m30"] {
            assert_eq!(duration(Some(broken), default), default, "{broken}");
        }
        assert_eq!(duration(None, default), default);
    }
}
