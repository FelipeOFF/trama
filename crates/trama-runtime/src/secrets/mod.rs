//! O cofre de segredos com nome (I51, I54 a I57).
//!
//! Um segredo tem um nome, com letras, dígitos e `_`, começando por letra ou `_`, e guarda um valor
//! ou uma referência `op://cofre/item/campo` do 1Password, resolvida pelo `op read` na hora do uso.
//! O valor e a referência ficam só no cofre cifrado da instância, ao lado das credenciais e com a
//! chave delas (F19). As opções de cada segredo ficam em `secrets.<NOME>` nas settings da
//! instância: a descrição, a redação, ligada por padrão, e os workspaces liberados. O agente lê e
//! muda as opções pela `trama_settings`; o valor nunca passa por elas. Um segredo declarado nas
//! settings sem valor no cofre fica pendente.
//!
//! Com a redação ligada, o valor sai do conteúdo da thread gravado no banco, que é o que o modelo
//! lê, e dos avisos de hook, por [`Secrets::redact`]. O runtime refaz o conjunto de redação a
//! cada envio e antes de cada turno; um valor que o 1Password ou o ambiente dão entra nele na
//! hora.

pub mod expansion;
mod onepassword;
mod release;

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex, PoisonError};

use serde::Deserialize;
use trama_core::{Redactions, SettingsChange, WorkspaceId};
use trama_db::WorkspaceAvailability;
use trama_extensions::Homes;
use trama_hooks::Provenance;
use trama_llm::credentials::{
    CredentialError, EnvironmentCredentials, EnvironmentSecret, StoredSecret, Vault,
    credential_env_vars,
};
use trama_tools::dotenv;
pub use trama_tools::dotenv::InvalidName;

use crate::bridge::Bridge;
use crate::environments::EnvironmentName;
use crate::options::EnvLookup;
use crate::{Instance, Options, Settings, SettingsError, SettingsScope};
pub use expansion::Expanded;

/// A seção das settings da instância com as opções de cada segredo, `secrets.<NOME>`.
pub const SECTION: &str = "secrets";

/// O nome de um segredo: letras ASCII, dígitos e `_`, começando por letra ou `_`, como o de uma
/// variável de ambiente.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SecretName(String);

impl FromStr for SecretName {
    type Err = InvalidName;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        dotenv::check_name(name).map(|()| Self(name.to_owned()))
    }
}

impl SecretName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SecretName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// O que o cofre guarda de um segredo, sem o valor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kept {
    /// Um valor.
    Value,
    /// Esta referência do 1Password, que não é segredo: ela só aponta o item.
    Reference(String),
}

/// As opções de um segredo em `secrets.<NOME>`, nas settings da instância.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct SecretOptions {
    /// Para que serve o segredo, para a pessoa e o agente lerem.
    pub description: Option<String>,
    /// Se o valor é redigido no conteúdo da thread e nos avisos de hook.
    pub redact: bool,
    /// Os workspaces para os quais o segredo está liberado: o id ou a raiz de cada um.
    pub workspaces: Vec<String>,
}

impl Default for SecretOptions {
    fn default() -> Self {
        Self {
            description: None,
            redact: true,
            workspaces: Vec::new(),
        }
    }
}

impl SecretOptions {
    /// Se o segredo está liberado para o workspace com este id e esta raiz (I55): um item de
    /// `workspaces` com o id, ou com a raiz, em caminho absoluto ou começando por `~/`, que vem de
    /// `home`.
    pub fn released_for(&self, workspace: WorkspaceId, root: &Path, home: Option<&Path>) -> bool {
        self.workspaces
            .iter()
            .any(|released| names_workspace(released, workspace, root, home))
    }
}

/// Se o texto cita o workspace com este id e esta raiz.
///
/// O texto é um item de `secrets.<NOME>.workspaces` ou uma chave de `environments.<nome>.paths`:
/// o id, ou a raiz em caminho absoluto ou começando por `~/`, que vem de `home`.
pub fn names_workspace(
    text: &str,
    workspace: WorkspaceId,
    root: &Path,
    home: Option<&Path>,
) -> bool {
    text == workspace.to_string()
        || expanded(text, home).is_some_and(|path| canonical(&path) == canonical(root))
}

/// O que está guardado de um ambiente remoto, sem o valor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvironmentCredential {
    /// A senha do SSH.
    Password,
    /// Uma chave privada própria.
    PrivateKey,
}

impl EnvironmentCredential {
    const fn of(secret: &EnvironmentSecret) -> Self {
        match secret {
            EnvironmentSecret::Password { .. } => Self::Password,
            EnvironmentSecret::PrivateKey { .. } => Self::PrivateKey,
        }
    }
}

/// Um workspace, pelo id e pela raiz, como `secrets.<NOME>.workspaces` o cita.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub root: PathBuf,
}

/// Onde um `${NOME}` aparece, o que decide se um segredo do cofre expande ali (I55).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// Nas settings da instância ou num arquivo pessoal, como o `~/.claude.json`: um segredo do
    /// cofre expande sempre.
    Personal,
    /// Numa fonte do workspace ou do projeto, como o `.trama/`, o `.claude/` e o `.mcp.json`: um
    /// segredo do cofre só expande liberado para este workspace, e nenhum fora de um workspace.
    Workspace(Option<Workspace>),
}

impl Reach {
    /// Onde fica um `${NOME}` de uma fonte com esta procedência, com o workspace do checkout, que
    /// só é buscado para uma fonte que chega com ele.
    pub async fn of(
        provenance: Provenance,
        workspace: impl Future<Output = Option<Workspace>> + Send,
    ) -> Self {
        match provenance {
            Provenance::Personal => Self::Personal,
            Provenance::Checkout => Self::Workspace(workspace.await),
        }
    }

    /// O workspace de uma fonte que vem com o checkout, quando ele é conhecido.
    pub const fn workspace(&self) -> Option<&Workspace> {
        match self {
            Self::Workspace(workspace) => workspace.as_ref(),
            Self::Personal => None,
        }
    }
}

/// O caminho com o `~` trocado pela pasta home, se ele é absoluto ou começa por `~/`.
fn expanded(path: &str, home: Option<&Path>) -> Option<PathBuf> {
    if path == "~" || path.starts_with("~/") {
        return home.map(|home| Homes::new(home).expand(path));
    }
    Some(PathBuf::from(path)).filter(|path| path.is_absolute())
}

/// O caminho real, sem symlinks; um caminho que não existe fica como está.
pub(crate) fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Um segredo na listagem: guardado no cofre, declarado nas settings ou os dois.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SecretEntry {
    pub name: SecretName,
    /// As opções das settings, ou as padrão quando ele não está declarado.
    pub options: SecretOptions,
    /// Se `secrets.<NOME>` está nas settings da instância.
    pub declared: bool,
    /// O que o cofre guarda; `None` num segredo pendente, declarado sem valor.
    pub kept: Option<Kept>,
    /// Se uma variável de ambiente com o nome passa na frente do cofre (I56).
    pub in_environment: bool,
}

impl SecretEntry {
    /// Se o segredo está declarado nas settings sem valor no cofre.
    pub const fn is_pending(&self) -> bool {
        self.kept.is_none()
    }
}

/// O que o `trama secret import` guardou.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Imported {
    /// Os segredos guardados, na ordem do arquivo.
    pub kept: Vec<(SecretName, Kept)>,
    /// As variáveis sem valor, que ficaram de fora.
    pub empty: Vec<SecretName>,
}

/// De onde veio o valor de um segredo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Da variável de ambiente com o nome, que passa na frente do cofre.
    Environment,
    /// Do valor guardado no cofre.
    Vault,
    /// Do 1Password, pela referência guardada no cofre.
    OnePassword,
}

/// O valor de um segredo e de onde ele veio.
#[derive(Clone, PartialEq, Eq)]
pub struct Found {
    pub value: String,
    pub source: Source,
}

impl fmt::Debug for Found {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Found")
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

/// Por que o cofre não fez o que foi pedido.
#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    /// O cofre não pôde ser lido ou gravado.
    #[error(transparent)]
    Credentials(#[from] CredentialError),
    /// As settings da instância não puderam ser lidas.
    #[error(transparent)]
    Settings(#[from] SettingsError),
    /// O valor dado está vazio.
    #[error("o valor de {name} está vazio: digite o valor ou passe-o pelo stdin")]
    EmptyValue { name: SecretName },
    /// O valor começa por `op://`, mas não é uma referência do 1Password que vale.
    #[error(
        "a referência do 1Password de {name} não vale: use op://cofre/item/campo ou \
         op://cofre/item/seção/campo"
    )]
    InvalidReference { name: SecretName },
    /// O arquivo do `import` não pôde ser lido.
    #[error("não foi possível ler {}: {source}", path.display())]
    EnvFile { path: PathBuf, source: io::Error },
    /// Uma linha do arquivo do `import` não vale.
    #[error("a linha {line} de {} não vale: {message}", path.display())]
    EnvLine {
        path: PathBuf,
        line: usize,
        message: String,
    },
    /// O segredo aponta para o 1Password, e o `op` não está no `PATH`.
    #[error(
        "o segredo {name} aponta para o 1Password, mas o `op` não está no PATH: instale o \
         1Password CLI ou guarde o valor com `trama secret set {name}`"
    )]
    OpMissing { name: SecretName },
    /// O `op read` da referência do segredo falhou.
    #[error("o `op read` do segredo {name} falhou: {message}")]
    OpFailed { name: SecretName, message: String },
}

impl SecretError {
    /// Se o erro é de uso: um valor, uma referência, um arquivo ou settings que não valem.
    pub const fn is_usage(&self) -> bool {
        matches!(
            self,
            Self::EmptyValue { .. }
                | Self::InvalidReference { .. }
                | Self::EnvLine { .. }
                | Self::Settings(SettingsError::Malformed { .. } | SettingsError::Invalid { .. })
        )
    }
}

/// O cofre de segredos de uma instância, com as opções das settings e o conjunto de redação. Os
/// clones dividem o cofre e o conjunto.
#[derive(Clone)]
pub struct Secrets {
    shared: Arc<Shared>,
}

struct Shared {
    /// As senhas e as chaves próprias dos ambientes remotos (R08).
    environments: EnvironmentCredentials,
    instance: Instance,
    vault: Vault,
    env: EnvLookup,
    home: Option<PathBuf>,
    redactions: Redactions,
    /// Os valores que o 1Password e o ambiente deram, pelo nome, que a redação não acha no cofre.
    resolved: Mutex<BTreeMap<String, String>>,
    /// O que o `op read` deu a cada referência desde o último [`Secrets::refresh`]: cada rodada
    /// de um turno expande os servidores MCP de novo, e o 1Password não é lido a cada uma.
    references: Mutex<BTreeMap<String, String>>,
}

impl fmt::Debug for Secrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Secrets")
            .field("instance", &self.shared.instance)
            .field("vault", &self.shared.vault)
            .field("redactions", &self.shared.redactions)
            .finish_non_exhaustive()
    }
}

impl Secrets {
    /// O cofre no diretório da instância, cifrado com a chave das credenciais de `options`, com o
    /// ambiente e a pasta home delas. Nada é lido aqui.
    pub fn new(instance: Instance, options: &Options) -> Self {
        Self {
            shared: Arc::new(Shared {
                vault: Vault::new(instance.dir(), options.keys.clone()),
                environments: EnvironmentCredentials::new(instance.dir(), options.keys.clone()),
                instance,
                env: options.env.clone(),
                home: options.home.clone(),
                redactions: Redactions::new(),
                resolved: Mutex::default(),
                references: Mutex::default(),
            }),
        }
    }

    /// O conjunto de redação que o runtime mantém: o banco o aplica ao gravar o conteúdo da
    /// thread.
    pub fn redactions(&self) -> &Redactions {
        &self.shared.redactions
    }

    /// O texto sem os valores com a redação ligada, como o de um aviso de hook.
    pub fn redact(&self, text: &str) -> String {
        self.shared.redactions.text(text).into_owned()
    }

    /// O aviso de mudança nas settings sem os valores com a redação ligada e sem as credenciais
    /// dos providers que o ambiente dá, cada uma como `[redacted:VARIÁVEL]` (I72).
    pub fn settings_change(&self, change: SettingsChange) -> SettingsChange {
        let credentials = Redactions::new();
        credentials.replace_vault(credential_env_vars().filter_map(|variable| {
            let value = (self.shared.env)(variable)?;
            Some((variable.to_owned(), value.trim().to_owned()))
        }));
        credentials.settings_change(self.shared.redactions.settings_change(change))
    }

    /// A pasta home onde o `~/` de `secrets.<NOME>.workspaces` começa.
    pub fn home(&self) -> Option<&Path> {
        self.shared.home.as_deref()
    }

    /// Guarda o segredo, no lugar do valor que houver. Um valor que começa por `op://` é guardado
    /// como referência do 1Password. Os espaços das pontas saem.
    pub async fn set(&self, name: &SecretName, value: &str) -> Result<Kept, SecretError> {
        let stored = stored(name, value.trim())?;
        let kept = kept(&stored);
        let entry = (name.as_str().to_owned(), stored);
        self.blocking(move |shared| Ok(shared.vault.set([entry])?))
            .await?;
        Ok(kept)
    }

    /// Guarda as variáveis do `.env` em `file`, cada uma no lugar do segredo de mesmo nome, numa
    /// gravação só. As sem valor ficam de fora; um arquivo com uma linha que não vale não guarda
    /// nada.
    pub async fn import(&self, file: &Path) -> Result<Imported, SecretError> {
        let text =
            tokio::fs::read_to_string(file)
                .await
                .map_err(|source| SecretError::EnvFile {
                    path: file.to_path_buf(),
                    source,
                })?;
        let assignments = dotenv::parse(&text).map_err(|invalid| SecretError::EnvLine {
            path: file.to_path_buf(),
            line: invalid.line,
            message: invalid.message,
        })?;
        let mut imported = Imported::default();
        let mut entries = BTreeMap::new();
        for assignment in assignments {
            // O nome já passou pela mesma regra do `SecretName`.
            let name = SecretName(assignment.name);
            if assignment.value.is_empty() {
                imported.empty.push(name);
                continue;
            }
            let stored = stored(&name, &assignment.value)?;
            imported.kept.push((name.clone(), kept(&stored)));
            entries.insert(name.0, stored);
        }
        if !entries.is_empty() {
            self.blocking(move |shared| Ok(shared.vault.set(entries)?))
                .await?;
        }
        Ok(imported)
    }

    /// O que está guardado de cada ambiente com credencial, pelo nome, sem o valor.
    pub async fn environment_credentials(
        &self,
    ) -> Result<Vec<(String, EnvironmentCredential)>, SecretError> {
        self.blocking(|shared| {
            Ok(shared
                .environments
                .all()?
                .into_iter()
                .map(|(name, secret)| (name, EnvironmentCredential::of(&secret)))
                .collect())
        })
        .await
    }

    /// A senha ou a chave própria guardada do ambiente, quando há uma.
    pub async fn environment_secret(
        &self,
        name: &EnvironmentName,
    ) -> Result<Option<EnvironmentSecret>, SecretError> {
        let name = name.to_string();
        self.blocking(move |shared| Ok(shared.environments.all()?.remove(&name)))
            .await
    }

    /// Guarda a senha ou a chave própria do ambiente, no lugar da que houver.
    pub async fn set_environment_credential(
        &self,
        name: &EnvironmentName,
        secret: EnvironmentSecret,
    ) -> Result<(), SecretError> {
        let name = name.to_string();
        self.blocking(move |shared| Ok(shared.environments.set(&name, secret)?))
            .await
    }

    /// Apaga a credencial do ambiente e diz se havia uma.
    pub async fn remove_environment_credential(
        &self,
        name: &EnvironmentName,
    ) -> Result<bool, SecretError> {
        let name = name.to_string();
        self.blocking(move |shared| Ok(shared.environments.remove(&name)?))
            .await
    }

    /// Apaga o valor do segredo e diz se havia um. As opções nas settings ficam, e o segredo
    /// declarado nelas passa a pendente.
    pub async fn remove(&self, name: &SecretName) -> Result<bool, SecretError> {
        let name = name.as_str().to_owned();
        self.blocking(move |shared| Ok(shared.vault.remove(&name)?))
            .await
    }

    /// Os segredos do cofre e os declarados nas settings, em ordem de nome, sem os valores.
    pub async fn list(&self) -> Result<Vec<SecretEntry>, SecretError> {
        self.blocking(|shared| {
            let stored = shared.vault.secrets()?;
            let settings = shared.settings()?;
            let mut entries: BTreeMap<String, SecretEntry> = BTreeMap::new();
            for (name, options) in declared(&settings)? {
                let name = name
                    .parse::<SecretName>()
                    .map_err(|error| invalid_name(&settings, &name, &error))?;
                entries.insert(name.0.clone(), shared.entry(name, options, true, None));
            }
            for (name, secret) in stored {
                let kept = Some(kept(&secret));
                if let Some(entry) = entries.get_mut(&name) {
                    entry.kept = kept;
                } else {
                    let parsed = SecretName(name.clone());
                    let entry = shared.entry(parsed, SecretOptions::default(), false, kept);
                    entries.insert(name, entry);
                }
            }
            Ok(entries.into_values().collect())
        })
        .await
    }

    /// As opções do segredo nas settings da instância, ou as padrão sem declaração.
    pub async fn options(&self, name: &SecretName) -> Result<SecretOptions, SecretError> {
        let name = name.as_str().to_owned();
        self.blocking(move |shared| Ok(shared.options(&name)?))
            .await
    }

    /// O valor do segredo no cofre, com a referência do 1Password resolvida pelo `op read`, ou
    /// `None` sem segredo guardado. O ambiente não conta: [`Secrets::lookup`] o lê antes.
    pub async fn resolve(&self, name: &SecretName) -> Result<Option<String>, SecretError> {
        Ok(self.in_vault(name).await?.map(|found| found.value))
    }

    /// O valor de `${NOME}` (I56): o da variável de ambiente com o nome, quando ela tem valor,
    /// senão o do cofre. O valor do ambiente de um segredo do cofre ou das settings entra na
    /// redação como o do cofre.
    pub async fn lookup(&self, name: &SecretName) -> Result<Option<Found>, SecretError> {
        let Some(value) = (self.shared.env)(name.as_str()).filter(|value| !value.is_empty()) else {
            return self.in_vault(name).await;
        };
        let key = name.as_str().to_owned();
        let known = self
            .blocking(move |shared| {
                Ok(shared.vault.secrets()?.contains_key(&key)
                    || declared(&shared.settings()?)?.contains_key(&key))
            })
            .await?;
        if known {
            self.remember(name, &value).await;
        }
        Ok(Some(Found {
            value,
            source: Source::Environment,
        }))
    }

    /// O valor de um `${NOME}` numa fonte em `reach` (I55, I56): o da variável de ambiente com o
    /// nome, quando ela tem valor, senão o do cofre. A variável que guarda a credencial de um
    /// provider não conta, como no ambiente dos servidores stdio e dos hooks: ela só vem do cofre.
    pub async fn expand(&self, name: &SecretName, reach: &Reach) -> Result<Expanded, SecretError> {
        match self.environment(name) {
            Some(value) => Ok(Expanded::Value(value)),
            None => self.from_vault(name, reach).await,
        }
    }

    /// Se a variável de ambiente com o nome tem valor e passa na frente do cofre num `${NOME}`:
    /// a de uma credencial de provider não passa.
    pub fn in_environment(&self, name: &SecretName) -> bool {
        self.environment(name).is_some()
    }

    fn environment(&self, name: &SecretName) -> Option<String> {
        (!is_credential(name.as_str()))
            .then(|| (self.shared.env)(name.as_str()))
            .flatten()
            .filter(|value| !value.is_empty())
    }

    /// O valor do segredo no cofre para um `${NOME}` numa fonte em `reach`, sem o ambiente: numa
    /// fonte que vem com o checkout, só o de um segredo liberado para o workspace dela (I55).
    pub async fn from_vault(
        &self,
        name: &SecretName,
        reach: &Reach,
    ) -> Result<Expanded, SecretError> {
        let (key, reach) = (name.as_str().to_owned(), reach.clone());
        let stored = self
            .blocking(move |shared| {
                let Some(stored) = shared.vault.secrets()?.remove(&key) else {
                    return Ok(None);
                };
                let released = match &reach {
                    Reach::Personal => true,
                    Reach::Workspace(None) => false,
                    Reach::Workspace(Some(workspace)) => shared.options(&key)?.released_for(
                        workspace.id,
                        &workspace.root,
                        shared.home.as_deref(),
                    ),
                };
                Ok(Some((stored, released)))
            })
            .await?;
        match stored {
            None => Ok(Expanded::Absent),
            Some((_, false)) => Ok(Expanded::Withheld),
            Some((stored, true)) => Ok(Expanded::Value(self.value_of(name, stored).await?.value)),
        }
    }

    /// Refaz o conjunto de redação com os valores do cofre e os que o 1Password e o ambiente
    /// deram, menos os dos segredos com a redação desligada nas settings, e com a senha ou a chave
    /// própria de cada ambiente, como `[redacted:env:<nome>]`. Depois dele, uma
    /// referência do 1Password é lida de novo na próxima vez que for usada.
    pub async fn refresh(&self) -> Result<(), SecretError> {
        self.shared
            .references
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.blocking(|shared| {
            let stored = shared.vault.secrets()?;
            // A senha e a chave própria de cada ambiente entram como `env:<nome>`.
            let environments: Vec<(String, String)> = shared
                .environments
                .all()?
                .into_iter()
                .map(|(name, secret)| (format!("env:{name}"), secret_value(secret)))
                .collect();
            let declared = declared(&shared.settings()?)?;
            let resolved = shared
                .resolved
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let values = stored
                .into_iter()
                .filter_map(|(name, secret)| match secret {
                    StoredSecret::Value { value } => Some((name, value)),
                    StoredSecret::Reference { .. } => None,
                })
                .chain(resolved)
                .filter(|(name, _)| declared.get(name).is_none_or(|options| options.redact))
                .chain(environments);
            shared.redactions.replace_vault(values);
            Ok(())
        })
        .await
    }

    async fn in_vault(&self, name: &SecretName) -> Result<Option<Found>, SecretError> {
        let key = name.as_str().to_owned();
        let stored = self
            .blocking(move |shared| Ok(shared.vault.secrets()?.remove(&key)))
            .await?;
        match stored {
            None => Ok(None),
            Some(stored) => self.value_of(name, stored).await.map(Some),
        }
    }

    /// O valor do que o cofre guarda do segredo, com a referência do 1Password resolvida, e já na
    /// redação.
    async fn value_of(
        &self,
        name: &SecretName,
        stored: StoredSecret,
    ) -> Result<Found, SecretError> {
        let found = match stored {
            StoredSecret::Value { value } => Found {
                value,
                source: Source::Vault,
            },
            StoredSecret::Reference { reference } => Found {
                value: self.read_reference(name, reference).await?,
                source: Source::OnePassword,
            },
        };
        self.remember(name, &found.value).await;
        Ok(found)
    }

    /// O valor da referência do 1Password: o que o `op read` deu desde o último
    /// [`Secrets::refresh`], ou o dele agora.
    async fn read_reference(
        &self,
        name: &SecretName,
        reference: String,
    ) -> Result<String, SecretError> {
        let references = || {
            self.shared
                .references
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        };
        if let Some(value) = references().get(&reference) {
            return Ok(value.clone());
        }
        let value = onepassword::read(&self.shared.env, name, &reference).await?;
        references().insert(reference, value.clone());
        Ok(value)
    }

    /// Guarda o valor resolvido para a redação e o redige já, salvo com a redação desligada nas
    /// settings. Sem settings que valham, redige.
    async fn remember(&self, name: &SecretName, value: &str) {
        let (name, value) = (name.as_str().to_owned(), value.to_owned());
        let _ = self
            .blocking(move |shared| {
                let redact = shared.options(&name).map_or(true, |options| options.redact);
                if redact {
                    shared.redactions.add_vault(&name, &value);
                }
                shared
                    .resolved
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(name, value);
                Ok(())
            })
            .await;
    }

    /// Roda `operation` fora do runtime: o keychain pode esperar a pessoa.
    async fn blocking<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Shared) -> Result<T, SecretError> + Send + 'static,
    ) -> Result<T, SecretError> {
        let shared = Arc::clone(&self.shared);
        match tokio::task::spawn_blocking(move || operation(&shared)).await {
            Ok(result) => result,
            Err(error) => std::panic::resume_unwind(error.into_panic()),
        }
    }
}

impl Shared {
    /// As settings da instância, o único escopo de `secrets`.
    fn settings(&self) -> Result<Settings, SettingsError> {
        Settings::load([(SettingsScope::Instance, self.instance.settings())])
    }

    fn options(&self, name: &str) -> Result<SecretOptions, SettingsError> {
        Ok(declared(&self.settings()?)?
            .remove(name)
            .unwrap_or_default())
    }

    fn entry(
        &self,
        name: SecretName,
        options: SecretOptions,
        declared: bool,
        kept: Option<Kept>,
    ) -> SecretEntry {
        let in_environment = (self.env)(name.as_str()).is_some_and(|value| !value.is_empty());
        SecretEntry {
            name,
            options,
            declared,
            kept,
            in_environment,
        }
    }
}

/// Se a variável com o nome guarda a credencial de um provider.
pub fn is_credential(name: &(impl AsRef<OsStr> + ?Sized)) -> bool {
    let name = name.as_ref();
    credential_env_vars().any(|variable| name == OsStr::new(variable))
}

/// O aviso de um `${NOME}` de um segredo do cofre que ficou vazio sem liberação (I55).
///
/// O `${NOME}` vem de uma fonte do workspace `workspace`, e o aviso traz o comando que o libera.
/// `place` diz onde o `${NOME}` estava, como "do servidor MCP `x` em <arquivo>".
pub fn withheld(name: &SecretName, workspace: Option<&Workspace>, place: &str) -> String {
    match workspace {
        Some(workspace) => format!(
            "o segredo `{name}` do cofre não está liberado para o workspace em {}, e o \
             `${{{name}}}` {place} ficou vazio; para liberar, rode `trama secret allow {name}` no \
             workspace",
            workspace.root.display()
        ),
        None => format!(
            "o segredo `{name}` do cofre só expande num workspace liberado para ele, e o \
             `${{{name}}}` {place} ficou vazio"
        ),
    }
}

/// O workspace do checkout em `checkout`, com a raiz dele, para a liberação dos segredos; `None`
/// fora de um workspace ou quando o banco não responde.
pub(crate) async fn workspace(db: &Bridge, checkout: &Path) -> Option<Workspace> {
    let dir = checkout.to_path_buf();
    let found = db
        .run(move |db| {
            let (WorkspaceAvailability::Open { workspace: id }
            | WorkspaceAvailability::OpenEnclosing { workspace: id, .. }) =
                db.workspace_availability(&dir)?
            else {
                return Ok(None);
            };
            let root = db.workspace_root(id)?.unwrap_or(dir);
            Ok(Some(Workspace { id, root }))
        })
        .await;
    found.unwrap_or_else(|error| {
        tracing::warn!(%error, "could not find the workspace of a checkout for the vault");
        None
    })
}

/// As opções de cada segredo declarado nas settings, pelo nome como está nelas.
fn declared(settings: &Settings) -> Result<BTreeMap<String, SecretOptions>, SettingsError> {
    settings
        .keys(SECTION)
        .into_iter()
        .map(|name| {
            let options = settings
                .get_at::<SecretOptions>(&[SECTION, &name])?
                .unwrap_or_default();
            Ok((name, options))
        })
        .collect()
}

fn invalid_name(settings: &Settings, name: &str, error: &InvalidName) -> SettingsError {
    SettingsError::invalid(
        &format!("{SECTION}.{name}"),
        settings.origin(&[SECTION, name]),
        error.to_string(),
    )
}

/// O que o cofre guarda para o valor dado: a referência, quando ele começa por `op://`.
fn stored(name: &SecretName, value: &str) -> Result<StoredSecret, SecretError> {
    if value.is_empty() {
        return Err(SecretError::EmptyValue { name: name.clone() });
    }
    if !value.starts_with(onepassword::SCHEME) {
        return Ok(StoredSecret::Value {
            value: value.to_owned(),
        });
    }
    if onepassword::is_reference(value) {
        Ok(StoredSecret::Reference {
            reference: value.to_owned(),
        })
    } else {
        Err(SecretError::InvalidReference { name: name.clone() })
    }
}

fn kept(stored: &StoredSecret) -> Kept {
    match stored {
        StoredSecret::Value { .. } => Kept::Value,
        StoredSecret::Reference { reference } => Kept::Reference(reference.clone()),
    }
}

/// A senha ou a chave própria de um ambiente, como estão guardadas.
fn secret_value(secret: EnvironmentSecret) -> String {
    match secret {
        EnvironmentSecret::Password { password } => password,
        EnvironmentSecret::PrivateKey { key } => key,
    }
}
