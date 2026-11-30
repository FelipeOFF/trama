//! Os hooks no turno de provider (I02, I05, I09, I17, I19 do grill do M4b).
//!
//! O runtime monta um [`Engine`] por processo: os hooks começam com o ambiente do processo, sem as
//! variáveis que guardam credenciais de provider, e os valores dessas variáveis somem dos textos
//! que um hook devolve. Cada rodada relê os hooks (H53): o bloco `hooks` de cada arquivo de
//! settings do Trama e do Claude Code, somados, ou nenhum com `disableAllHooks`, e as listas que
//! limitam os hooks `http` (`allowedHttpHookUrls` e `httpHookAllowedEnvVars`), também somadas.
//!
//! Os hooks do frontmatter das skills invocadas na thread entram depois dos das settings, com o
//! bloco gravado na invocação, e valem até o fim da thread (I13). Invocar a skill de novo registra
//! os hooks dela de novo, no lugar dos anteriores. Um hook `once` de skill que roda bem sai: o
//! disparo grava a saída no banco, e nem este processo nem outro o rodam de novo.
//!
//! [`Hooks::fire`] dispara um evento na thread do turno, e cada aviso do disparo sai para quem
//! acompanha o turno em [`TurnEvent::Hook`] assim que o hook termina, também sem os valores do
//! cofre com a redação ligada (I51). Quem dispara guarda os avisos no transcript, junto do que o
//! evento mudou. Os hooks em segundo plano deixam o que respondem no motor, e [`deliver_later`]
//! grava isso antes do request da rodada seguinte, na mesma thread, menos o contexto de um
//! `SessionStart` que a thread já tem.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Map, Value};
use tokio::sync::mpsc;
use trama_core::{ContentBlock, HookEvent, HookNoticeKind, Role, ThreadId, WorkspaceId};
use trama_db::SkillInvocation;
use trama_extensions::{
    ClaudeFile, ClaudeSettings, Homes, HookCatalog, HookOrigin, SourcedHook, claude_code,
};
use trama_hooks::{
    Engine, Firing, Handler, HttpPolicy, Later, Outcome, SecretRequest, SecretSource, Session,
};
use trama_llm::{CancellationToken, credentials};

use crate::bridge::Bridge;
use crate::hook_mcp::HookMcp;
use crate::hook_model::HookModel;
use crate::hook_secrets;
use crate::options::EnvLookup;
use crate::round::TurnContext;
use crate::runtime::Inner;
use crate::secrets::{self, Reach, SecretName};
use crate::{
    Runtime, RuntimeError, Settings, SettingsError, SettingsSchema, SettingsScope, TurnEvent,
    plugins, skills,
};

/// A setting dos hooks, no schema do Claude Code (I17).
pub const HOOKS_SETTING: &str = claude_code::HOOKS;

/// A setting que desliga todos os hooks.
pub const DISABLE_ALL_HOOKS_SETTING: &str = claude_code::DISABLE_ALL_HOOKS;

/// A setting das URLs que os hooks `http` podem chamar, com `*` como curinga.
pub const ALLOWED_HTTP_HOOK_URLS_SETTING: &str = claude_code::ALLOWED_HTTP_HOOK_URLS;

/// A setting das variáveis que os headers dos hooks `http` podem expandir.
pub const HTTP_HOOK_ALLOWED_ENV_VARS_SETTING: &str = claude_code::HTTP_HOOK_ALLOWED_ENV_VARS;

/// A setting que liga as fontes do Claude Code: os hooks do `~/.claude/settings.json` e do
/// `.claude/settings.json` e do `.claude/settings.local.json` do checkout (I05) e os plugins
/// (I15).
pub const CLAUDE_CODE_SETTING: &str = "claude_code.enabled";

/// O motor de hooks do processo: o ambiente sem as credenciais dos providers, com o HOME do
/// runtime quando ele tem um, e os valores dessas credenciais na redação.
pub fn engine(env: &EnvLookup, home: Option<&Path>) -> Engine {
    let secrets = credentials::credential_env_vars().filter_map(|name| env(name));
    Engine::new(environment(std::env::vars_os(), home)).redacting(secrets)
}

/// O ambiente dos hooks a partir das variáveis do processo: sem as que guardam credenciais de
/// provider, e com o HOME do runtime quando ele tem um.
fn environment(
    vars: impl Iterator<Item = (OsString, OsString)>,
    home: Option<&Path>,
) -> Vec<(OsString, OsString)> {
    let mut environment: Vec<(OsString, OsString)> = vars
        .filter(|(name, _)| !secrets::is_credential(name) && (home.is_none() || name != "HOME"))
        .collect();
    if let Some(home) = home {
        environment.push(("HOME".into(), home.as_os_str().to_owned()));
    }
    environment
}

/// Os hooks que valem num checkout e o que ficou de fora deles.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct HookList {
    /// Os hooks, da fonte que vale mais para a que vale menos; nenhum quando o `disableAllHooks`
    /// desliga todos.
    pub catalog: HookCatalog,
    /// O que ficou de fora, cada problema com o arquivo; nenhum quando o `disableAllHooks` desliga
    /// todos os hooks.
    pub problems: Vec<String>,
    /// Se o `disableAllHooks` desliga todos os hooks.
    pub disabled: bool,
    /// O arquivo do `disableAllHooks: true` que desliga todos os hooks; `None` sem ele ou num
    /// valor dado na hora.
    pub disabled_in: Option<PathBuf>,
}

/// Os hooks que valem num checkout: os das settings do Trama e, com [`CLAUDE_CODE_SETTING`]
/// ligada, os dos arquivos do Claude Code, somados da fonte que vale mais para a que vale menos, e
/// o que ficou de fora deles. Com o `disableAllHooks`, nenhum. Sem checkout, os arquivos do
/// Claude Code são só o `~/.claude/settings.json`.
///
/// O `disableAllHooks` segue a precedência do Claude Code, com as settings do Trama na frente dos
/// arquivos dele, como a camada de flag: o workspace, a instância, o `.claude/settings.local.json`,
/// o `.claude/settings.json` e o `~/.claude/settings.json`. Vale o da primeira fonte que o define.
pub fn list(settings: &Settings, home: Option<&Path>, checkout: Option<&Path>) -> HookList {
    let claude = claude_settings(settings, home, checkout);
    let disabled = match settings
        .get::<bool>(DISABLE_ALL_HOOKS_SETTING)
        .ok()
        .flatten()
    {
        Some(disabled) => disabled.then(|| {
            settings
                .origin(&[DISABLE_ALL_HOOKS_SETTING])
                .map(Path::to_path_buf)
        }),
        None => claude
            .as_ref()
            .and_then(ClaudeSettings::disable_all_hooks)
            .and_then(|(disabled, file)| disabled.then(|| Some(file.to_path_buf()))),
    };
    if let Some(file) = disabled {
        return HookList {
            disabled: true,
            disabled_in: file,
            ..HookList::default()
        };
    }
    let mut catalog = HookCatalog::default();
    let mut problems = Vec::new();
    for (scope, file, hooks) in settings.each_file(HOOKS_SETTING).into_iter().rev() {
        let origin = match scope {
            SettingsScope::Instance => HookOrigin::Instance(file.to_path_buf()),
            SettingsScope::Workspace => HookOrigin::Workspace(file.to_path_buf()),
        };
        let (hooks, unknown) = described(file, hooks);
        problems.extend(unknown);
        problems.extend(catalog.add(&origin, &hooks).iter().map(ToString::to_string));
    }
    if let Some(claude) = &claude {
        problems.extend(claude.problems().iter().map(ToString::to_string));
        problems.extend(
            claude
                .add_hooks(&mut catalog)
                .iter()
                .map(ToString::to_string),
        );
        problems.extend(add_plugins(
            settings,
            (home, checkout),
            claude,
            &mut catalog,
        ));
    }
    catalog.restrict_http(http_policy(settings, claude.as_ref()));
    HookList {
        catalog,
        problems,
        ..HookList::default()
    }
}

/// O que as settings do Trama e, com as fontes do Claude Code ligadas, os arquivos dele deixam os
/// hooks `http` fazer: as listas de cada arquivo que as define, somadas, como no Claude Code.
pub fn http_policy(settings: &Settings, claude: Option<&ClaudeSettings>) -> HttpPolicy {
    let texts = |value: &Value| -> Vec<String> {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    };
    let mut policy = HttpPolicy::default();
    for (_, _, urls) in settings.each_file(ALLOWED_HTTP_HOOK_URLS_SETTING) {
        policy.allow_urls(texts(urls));
    }
    for (_, _, names) in settings.each_file(HTTP_HOOK_ALLOWED_ENV_VARS_SETTING) {
        policy.allow_env_vars(texts(names));
    }
    if let Some(claude) = claude {
        policy.include(&claude.http_policy());
    }
    policy
}

/// Soma ao catálogo os hooks dos plugins habilitados no checkout e devolve o que ficou de fora
/// deles e dos plugins.
fn add_plugins(
    settings: &Settings,
    (home, checkout): (Option<&Path>, Option<&Path>),
    claude: &ClaudeSettings,
    catalog: &mut HookCatalog,
) -> Vec<String> {
    let plugins = plugins::read(settings, home, checkout, claude);
    let mut problems: Vec<String> = plugins.problems().iter().map(ToString::to_string).collect();
    for plugin in plugins.enabled() {
        problems.extend(plugin.problems.iter().map(ToString::to_string));
        problems.extend(catalog.add_plugin(plugin).iter().map(ToString::to_string));
    }
    problems
}

/// Soma aos hooks que valem os do frontmatter das skills invocadas na thread, depois dos das
/// settings, menos os `once` que já saíram, com os problemas dos que ficam de fora. Nada com o
/// `disableAllHooks`.
pub fn add_skills(list: &mut HookList, skills: &[SkillInvocation], checkout: &Path) {
    if list.disabled {
        return;
    }
    let checkout = secrets::canonical(checkout);
    for invocation in latest(skills) {
        if let Some(hooks) = &invocation.hooks {
            let origin = HookOrigin::Skill {
                file: invocation.path.clone(),
                invocation: invocation.id,
                project: secrets::canonical(&invocation.path).starts_with(&checkout),
            };
            let added = list.catalog.add_except(&origin, hooks, &invocation.spent);
            list.problems.extend(added.iter().map(ToString::to_string));
        }
    }
}

/// A última invocação de cada skill, na ordem em que a skill foi invocada pela primeira vez.
fn latest(skills: &[SkillInvocation]) -> Vec<&SkillInvocation> {
    let mut latest: Vec<&SkillInvocation> = Vec::new();
    for invocation in skills {
        match latest.iter_mut().find(|seen| seen.name == invocation.name) {
            Some(seen) => *seen = invocation,
            None => latest.push(invocation),
        }
    }
    latest
}

/// Os arquivos do Claude Code do checkout, lidos pelas settings quando [`CLAUDE_CODE_SETTING`]
/// está ligada.
pub fn claude_settings(
    settings: &Settings,
    home: Option<&Path>,
    checkout: Option<&Path>,
) -> Option<ClaudeSettings> {
    plugins::claude_code_enabled(settings).then(|| {
        let files = ClaudeFile::settings(home.map(Homes::new).as_ref(), checkout);
        ClaudeSettings::of(&settings.claude().read(files))
    })
}

/// Os avisos da conferência nos arquivos do Claude Code e nos plugins habilitados, valendo ou não
/// o `disableAllHooks`: o arquivo que não vale, o que fica de fora dos plugins, os hooks que ficam
/// de fora e os de um tipo que o Trama ainda não roda. Os arquivos do Claude Code e os plugins não
/// passam pelo schema do Trama, então nada disso é erro das settings.
fn claude_warnings(
    settings: &Settings,
    home: Option<&Path>,
    checkout: Option<&Path>,
) -> Vec<String> {
    let Some(claude) = claude_settings(settings, home, checkout) else {
        return Vec::new();
    };
    let mut catalog = HookCatalog::default();
    let mut warnings: Vec<String> = claude.problems().iter().map(ToString::to_string).collect();
    warnings.extend(
        claude
            .add_hooks(&mut catalog)
            .iter()
            .map(ToString::to_string),
    );
    warnings.extend(add_plugins(
        settings,
        (home, checkout),
        &claude,
        &mut catalog,
    ));
    for sourced in catalog.sourced() {
        if let Handler::NotRun(kind) = &sourced.hook.handler {
            warnings.push(not_run(kind, sourced.hook.event, sourced.origin.file()));
        }
    }
    warnings
}

/// O aviso de um hook de um tipo que o Trama aceita e ainda não roda.
fn not_run(kind: &str, event: HookEvent, file: &Path) -> String {
    format!(
        "o hook `{kind}` do {event} em {} é aceito e ainda não roda no Trama",
        file.display()
    )
}

/// Os avisos dos hooks do Claude Code em cada checkout do workspace, a raiz e os repositórios, ou
/// só os do `~/.claude/settings.json` fora de um workspace. Cada aviso aparece uma vez.
pub async fn check_claude(
    inner: &Inner,
    settings: &Settings,
    workspace: Option<WorkspaceId>,
) -> Result<Vec<String>, RuntimeError> {
    let roots = skills::workspace_roots(inner, workspace).await?;
    let checkouts: Vec<Option<&Path>> = if roots.is_empty() {
        vec![None]
    } else {
        roots.iter().map(|root| Some(root.as_path())).collect()
    };
    let mut warnings: Vec<String> = Vec::new();
    for checkout in checkouts {
        for warning in claude_warnings(settings, inner.home.as_deref(), checkout) {
            if !warnings.contains(&warning) {
                warnings.push(warning);
            }
        }
    }
    Ok(warnings)
}

impl Runtime {
    /// Os hooks que um turno de provider num checkout deste diretório rodaria (I44): os das
    /// settings do Trama e os dos arquivos do Claude Code do checkout, com as settings do
    /// workspace quando o diretório está num. Fora de um workspace, só os da instância e os do
    /// `~/.claude/settings.json`.
    pub async fn hooks(&self, dir: impl Into<PathBuf>) -> Result<HookList, RuntimeError> {
        let (settings, checkout) = self.checkout_settings(dir).await?;
        Ok(list(
            &settings,
            self.inner.home.as_deref(),
            checkout.as_deref(),
        ))
    }

    /// As settings que um turno num checkout deste diretório leria, com as do workspace quando o
    /// diretório está num, e a raiz do checkout; fora de um workspace, só as da instância.
    pub(crate) async fn checkout_settings(
        &self,
        dir: impl Into<PathBuf>,
    ) -> Result<(Settings, Option<PathBuf>), RuntimeError> {
        let (settings_root, checkout) = match self.existing_workspace(dir).await? {
            Some(opened) => {
                let workspace = opened.workspace.id;
                let root = self
                    .inner
                    .db
                    .run(move |db| db.workspace_root(workspace))
                    .await?;
                (root, Some(opened.checkout.root))
            }
            None => (None, None),
        };
        Ok((self.inner.settings(settings_root.as_deref())?, checkout))
    }
}

/// Os tipos de handler sem suporte já avisados num turno: cada um avisa uma vez por turno.
pub type Warned = Arc<Mutex<HashSet<String>>>;

/// O que a conferência das settings acha nos hooks de cada arquivo, valendo ou não o
/// `disableAllHooks`: os hooks que não valem, como erro com o lugar e o arquivo, e os de um tipo
/// que o Trama aceita e ainda não roda, como aviso.
pub fn check(settings: &Settings) -> (Vec<SettingsError>, Vec<String>) {
    let mut problems = Vec::new();
    let mut warnings = Vec::new();
    for (_, file, hooks) in settings.each_file(HOOKS_SETTING) {
        let (hooks, unknown) = described(file, hooks);
        warnings.extend(unknown);
        let parsed = trama_hooks::parse(&hooks);
        problems.extend(
            parsed
                .problems
                .into_iter()
                .map(|problem| SettingsError::invalid(&problem.at, Some(file), problem.message)),
        );
        for hook in &parsed.hooks {
            if let Handler::NotRun(kind) = &hook.handler {
                let warning = not_run(kind, hook.event, file);
                if !warnings.contains(&warning) {
                    warnings.push(warning);
                }
            }
        }
    }
    (problems, warnings)
}

/// O bloco `hooks` de um arquivo de settings do Trama sem os eventos, os grupos e os hooks com uma
/// chave que o schema não descreve, como os de um Claude Code mais novo, e o aviso de cada um (I68
/// do grill do M4b). O resto do bloco vale. Um grupo que fica de fora vira um grupo vazio, para os
/// problemas dos outros grupos apontarem o lugar deles no arquivo.
fn described(file: &Path, hooks: &Value) -> (Value, Vec<String>) {
    let (Ok(schema), Value::Object(events)) = (SettingsSchema::trama(), hooks) else {
        return (hooks.clone(), Vec::new());
    };
    let left_out = |at: &str, message: &str| {
        format!(
            "o hook `{at}` em {} não vale e fica de fora: {message}",
            file.display()
        )
    };
    let mut warnings = Vec::new();
    let mut kept = Map::new();
    for (event, groups) in events {
        let at = format!("{HOOKS_SETTING}.{event}");
        if !schema.describes(&[HOOKS_SETTING, event]) {
            warnings.push(left_out(&at, "o evento não existe no Claude Code"));
            continue;
        }
        let groups = match groups {
            Value::Array(groups) => groups
                .iter()
                .enumerate()
                .map(|(index, group)| {
                    let at = format!("{at}[{index}]");
                    let path = [HOOKS_SETTING, event, "0"];
                    described_group(schema, &path, group, &at, &mut |at, key| {
                        warnings.push(left_out(at, &format!("a chave `{key}` não existe")));
                    })
                })
                .collect(),
            other => other.clone(),
        };
        kept.insert(event.clone(), groups);
    }
    (Value::Object(kept), warnings)
}

/// O grupo sem os hooks com uma chave que o schema não descreve, ou um grupo vazio quando a chave
/// é do próprio grupo.
fn described_group(
    schema: &SettingsSchema,
    path: &[&str; 3],
    group: &Value,
    at: &str,
    warn: &mut impl FnMut(&str, &str),
) -> Value {
    let Value::Object(members) = group else {
        return group.clone();
    };
    if let Some(key) = schema.unknown_in(path, members) {
        warn(at, key);
        return Value::Object(Map::from_iter([(
            HOOKS_SETTING.to_owned(),
            Value::Array(Vec::new()),
        )]));
    }
    let mut group = members.clone();
    if let Some(Value::Array(handlers)) = group.get_mut(HOOKS_SETTING) {
        let handler_path = [path[0], path[1], path[2], HOOKS_SETTING, "0"];
        let mut index = 0;
        handlers.retain(|handler| {
            let unknown = handler
                .as_object()
                .and_then(|handler| schema.unknown_in(&handler_path, handler));
            if let Some(key) = unknown {
                warn(&format!("{at}.{HOOKS_SETTING}[{index}]"), key);
            }
            index += 1;
            unknown.is_none()
        });
    }
    Value::Object(group)
}

/// Os hooks de um turno numa thread: o motor do processo, os hooks que valem na rodada, para
/// onde vão os avisos, o que o turno já avisou e os hooks `once` que saíram.
#[derive(Debug, Clone)]
pub struct Hooks {
    engine: Arc<Engine>,
    catalog: Arc<HookCatalog>,
    session: Session,
    events: mpsc::UnboundedSender<TurnEvent>,
    warned: Warned,
    redactions: trama_core::Redactions,
    /// O banco, onde um hook `once` grava que saiu.
    db: Bridge,
    thread: ThreadId,
    /// Os hooks `once` que saíram desde que o catálogo foi lido, pela invocação e pela posição.
    spent: Arc<Mutex<HashSet<(i64, usize)>>>,
    /// O MCP da thread que os hooks veem.
    mcp: HookMcp,
    /// The parent of a native child, which every hook of the child gets apart (L118).
    parent: Option<ThreadId>,
}

impl Hooks {
    /// Os hooks do turno na sessão da thread `thread`, cujo checkout está em `root`, com o motor
    /// do processo, ou `None` sem nenhum hook. O `statusMessage` de um hook que começa sai em
    /// [`TurnEvent::Hook`], os tipos sem suporte avisam uma vez em `warned`, que o turno inteiro
    /// divide, e os avisos saem sem os valores do cofre com a redação ligada.
    pub fn new(
        inner: &Inner,
        catalog: Arc<HookCatalog>,
        thread: ThreadId,
        root: PathBuf,
        events: mpsc::UnboundedSender<TurnEvent>,
        warned: Warned,
    ) -> Option<Self> {
        (!catalog.is_empty()).then(|| {
            plugin_data(&catalog);
            let status = events.clone();
            let redactions = inner.redactions();
            let status_redactions = redactions.clone();
            let session = Session {
                status: Some(Arc::new(move |notice| {
                    let notice = status_redactions.hook_notice(notice);
                    let _ = status.send(TurnEvent::Hook(notice));
                })),
                http: catalog.http_policy().clone(),
                secrets: Some(secret_source(inner, &root, &events, &warned)),
                ..session(inner, thread, root)
            };
            Self {
                engine: Arc::clone(&inner.hooks),
                catalog,
                session,
                events,
                warned,
                redactions,
                db: inner.db.clone(),
                thread,
                spent: Arc::default(),
                mcp: HookMcp::default(),
                parent: None,
            }
        })
    }

    /// Os mesmos hooks, com o MCP da thread, que os hooks `mcp_tool` chamam.
    #[must_use]
    pub fn with_mcp(mut self, mcp: HookMcp) -> Self {
        self.session.mcp = Some(mcp.source());
        self.mcp = mcp;
        self
    }

    /// The same hooks in a native child of `parent`, whose session each input names apart
    /// (L118).
    #[must_use]
    pub const fn in_child_of(mut self, parent: Option<ThreadId>) -> Self {
        self.parent = parent;
        self
    }

    /// Os mesmos hooks, com o modelo que responde aos hooks `prompt` (I16).
    #[must_use]
    pub fn with_model(mut self, model: &HookModel) -> Self {
        self.session.model = Some(model.source());
        self
    }

    /// Os outros nomes de uma tool como o hook a vê, que também casam nos matchers: os de uma tool
    /// MCP pelos outros nomes do servidor dela (I47).
    pub fn aliases(&self, tool: &str) -> Vec<String> {
        self.mcp.aliases(tool)
    }

    /// A raiz do checkout da thread.
    pub fn root(&self) -> &Path {
        &self.session.root
    }

    /// Se algum hook da rodada é do evento.
    pub fn declares(&self, event: HookEvent) -> bool {
        crate::turn_end::declares(&self.catalog, event)
    }

    /// Dispara o evento e manda cada aviso a quem acompanha o turno. Um hook de um tipo que o
    /// Trama ainda não roda avisa uma vez por turno.
    pub async fn fire(&self, firing: &Firing, cancel: &CancellationToken) -> Outcome {
        let live: Vec<&SourcedHook> = {
            let spent = self.spent.lock().unwrap_or_else(PoisonError::into_inner);
            self.catalog
                .sourced()
                .iter()
                .filter(|sourced| once(sourced).is_none_or(|key| !spent.contains(&key)))
                .collect()
        };
        let with_parent;
        let firing = match self.parent {
            Some(parent) => {
                let mut extended = firing.clone();
                extended.fields.insert(
                    crate::subagents::PARENT_SESSION_FIELD.to_owned(),
                    parent.to_string().into(),
                );
                with_parent = extended;
                &with_parent
            }
            None => firing,
        };
        let tracked = self
            .engine
            .fire_tracked(
                live.iter().map(|sourced| &sourced.hook),
                &self.session,
                firing,
                cancel,
            )
            .await;
        self.spend(&live, &tracked.succeeded).await;
        let mut outcome = tracked.outcome;
        outcome.notices.retain(|notice| {
            notice.kind != HookNoticeKind::Skipped
                || self
                    .warned
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(notice.text.clone())
        });
        let redactions = &self.redactions;
        outcome.notices = std::mem::take(&mut outcome.notices)
            .into_iter()
            .map(|notice| redactions.hook_notice(notice))
            .collect();
        for notice in &outcome.notices {
            tracing::debug!(event = %notice.event, kind = ?notice.kind, "hook changed the turn");
            let _ = self.events.send(TurnEvent::Hook(notice.clone()));
        }
        outcome
    }
}

impl Hooks {
    /// Grava que saíram os hooks `once` de skill que rodaram bem, cada um uma vez, mesmo com
    /// chamadas em paralelo.
    async fn spend(&self, live: &[&SourcedHook], succeeded: &[usize]) {
        let keys = succeeded
            .iter()
            .filter_map(|&position| live.get(position))
            .filter_map(|sourced| once(sourced));
        for key in keys {
            if !self
                .spent
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(key)
            {
                continue;
            }
            let (invocation, position) = key;
            let spent = self
                .db
                .write(self.thread, move |db, version| {
                    db.spend_skill_hook(invocation, position, version)
                })
                .await;
            if let Err(error) = spent {
                tracing::warn!(%error, "could not record that a once hook left");
            }
        }
    }
}

/// O cofre dos headers dos hooks `http` do checkout em `root` (I55, I56): o segredo que o ambiente
/// do hook não tem, de qualquer fonte pessoal, ou, de uma fonte que chega com o checkout, só
/// liberado para o workspace dele. Sem liberação, ou com o cofre ilegível, o header vai sem ele, e
/// o aviso sai uma vez por turno.
fn secret_source(
    inner: &Inner,
    root: &Path,
    events: &mpsc::UnboundedSender<TurnEvent>,
    warned: &Warned,
) -> SecretSource {
    let (secrets, db, root) = (inner.secrets.clone(), inner.db.clone(), root.to_path_buf());
    let (events, warned) = (events.clone(), Arc::clone(warned));
    Arc::new(move |request: SecretRequest| {
        let (secrets, db, root) = (secrets.clone(), db.clone(), root.clone());
        let (events, warned) = (events.clone(), Arc::clone(&warned));
        Box::pin(async move {
            let name = request.name.parse::<SecretName>().ok()?;
            let reach = Reach::of(request.provenance, secrets::workspace(&db, &root)).await;
            let warning =
                match hook_secrets::vault_header(&secrets, &name, &reach, &request.url).await {
                    Ok(found) => return found,
                    Err(warning) => warning,
                };
            let fresh = warned
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(warning.clone());
            if fresh {
                tracing::warn!(secret = %name, "a vault secret stayed out of an http hook");
                let _ = events.send(TurnEvent::SecretWithheld { warning });
            }
            None
        })
    })
}

/// Cria a pasta de dados de cada plugin com hooks, como o Claude Code faz antes de o plugin usá-la.
pub fn plugin_data(catalog: &HookCatalog) {
    let data = catalog
        .sourced()
        .iter()
        .filter(|sourced| matches!(sourced.origin, HookOrigin::Plugin { .. }))
        .flat_map(|sourced| &sourced.hook.environment)
        .filter(|(name, _)| name == "CLAUDE_PLUGIN_DATA")
        .map(|(_, dir)| PathBuf::from(dir));
    let mut created = HashSet::new();
    for dir in data.filter(|dir| created.insert(dir.clone())) {
        if let Err(error) = std::fs::create_dir_all(&dir) {
            tracing::warn!(%error, dir = %dir.display(), "could not create the plugin data folder");
        }
    }
}

/// A invocação e a posição de um hook `once` de skill, o que ele grava ao sair; `None` nos outros
/// hooks, em que o `once` não vale.
const fn once(sourced: &SourcedHook) -> Option<(i64, usize)> {
    match &sourced.origin {
        HookOrigin::Skill { invocation, .. } if sourced.hook.once => {
            Some((*invocation, sourced.position))
        }
        _ => None,
    }
}

/// A sessão dos hooks de uma thread: o id dela, o checkout, o JSONL dela (I08, I20) e a pasta dos
/// arquivos dela na instância, onde ficam os textos de hook acima do limite.
pub fn session(inner: &Inner, thread: ThreadId, root: PathBuf) -> Session {
    Session {
        transcript: Some(inner.instance.transcript(thread)),
        outputs: Some(inner.instance.thread_files(thread)),
        ..Session::new(thread.to_string(), root)
    }
}

/// O contexto de um hook como o modelo o lê: um lembrete de sistema, com as tags de lembrete do
/// texto escapadas, como no Claude Code.
pub fn reminder(event: HookEvent, text: &str) -> String {
    let text = text
        .replace("<system-reminder", "&lt;system-reminder")
        .replace("</system-reminder", "&lt;/system-reminder");
    format!("<system-reminder>\n{event} hook additional context: {text}\n</system-reminder>")
}

/// Grava, antes do request da rodada, o que os hooks em segundo plano da thread deixaram desde a
/// última vez: os contextos numa mensagem `user` que o modelo lê, com os avisos deles, e os avisos
/// em [`TurnEvent::Hook`], sem os valores do cofre com a redação ligada. Sem contexto, os avisos só
/// saem em eventos. Diz se gravou a mensagem.
pub async fn deliver_later(context: &TurnContext) -> Result<bool, RuntimeError> {
    let mut later = context
        .inner
        .hooks
        .take_later(&context.turn.thread_id.to_string());
    let (starts, mut kept): (Vec<_>, Vec<_>) = std::mem::take(&mut later.context)
        .into_iter()
        .partition(|(event, _)| *event == HookEvent::SubagentStart);
    let starts = starts.into_iter().map(|(_, text)| text).collect();
    kept.extend(
        fresh_subagent_starts(context, starts)
            .await?
            .into_iter()
            .map(|text| (HookEvent::SubagentStart, text)),
    );
    later.context = kept;
    drop_repeated_starts(context, &mut later).await?;
    let redactions = context.inner.redactions();
    later.notices = std::mem::take(&mut later.notices)
        .into_iter()
        .map(|notice| redactions.hook_notice(notice))
        .collect();
    for notice in &later.notices {
        context.notify(TurnEvent::Hook(notice.clone()));
    }
    if later.context.is_empty() {
        return Ok(false);
    }
    let text = later
        .context
        .iter()
        .map(|(event, text)| reminder(*event, text))
        .collect::<Vec<_>>()
        .join("\n");
    let content: Vec<ContentBlock> = std::iter::once(ContentBlock::Text { text })
        .chain(later.notices.into_iter().map(ContentBlock::Hook))
        .collect();
    let (thread, turn) = (context.turn.thread_id, context.turn.id);
    context
        .inner
        .db
        .write(thread, move |db, version| {
            db.append_message(turn, Role::User, content.clone(), version)
        })
        .await?;
    Ok(true)
}

/// The `SubagentStart` contexts the child's visible context does not have yet (L117): the hook
/// fires on every turn of the child, and its context goes in once.
pub async fn fresh_subagent_starts(
    context: &TurnContext,
    mut texts: Vec<String>,
) -> Result<Vec<String>, RuntimeError> {
    if texts.is_empty() {
        return Ok(texts);
    }
    let history = subagent_start_history(context).await?;
    texts.retain(|text| {
        let wrapped = reminder(HookEvent::SubagentStart, text);
        !history.iter().any(|known| known.contains(&wrapped))
    });
    Ok(texts)
}

/// The user text still visible to a resumed subagent, including its earlier hook reminders.
async fn subagent_start_history(context: &TurnContext) -> Result<Vec<String>, RuntimeError> {
    let thread = context.turn.thread_id;
    let transcript = context
        .inner
        .db
        .run(move |db| db.load_transcript(thread))
        .await?;
    Ok(
        crate::compaction::visible_messages(transcript, &context.model)
            .into_iter()
            .filter(|message| {
                message.role == Role::User
                    && message.content.iter().any(|block| {
                        matches!(block, ContentBlock::Hook(notice)
                            if notice.event == HookEvent::SubagentStart
                                && notice.kind == HookNoticeKind::Context)
                    })
            })
            .flat_map(|message| message.content)
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text),
                _ => None,
            })
            .collect(),
    )
}

/// Tira do que os hooks em segundo plano deixaram o contexto de um `SessionStart` que a thread já
/// tem, com o aviso dele. O `SessionStart` roda de novo em cada processo que retoma a thread, e,
/// como no Claude Code, o hook em segundo plano não repete o mesmo texto.
async fn drop_repeated_starts(
    context: &TurnContext,
    later: &mut Later,
) -> Result<(), RuntimeError> {
    if !later
        .context
        .iter()
        .any(|(event, _)| *event == HookEvent::SessionStart)
    {
        return Ok(());
    }
    let thread = context.turn.thread_id;
    let transcript = context
        .inner
        .db
        .run(move |db| db.load_transcript(thread))
        .await?;
    let mut seen: Vec<String> = transcript
        .turns
        .into_iter()
        .flat_map(|record| record.messages)
        .flat_map(|message| message.content)
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text),
            _ => None,
        })
        .collect();
    let mut repeated = Vec::new();
    later.context.retain(|(event, text)| {
        if *event != HookEvent::SessionStart {
            return true;
        }
        let wrapped = reminder(*event, text);
        if seen.iter().any(|known| known.contains(&wrapped)) {
            repeated.push(text.clone());
            return false;
        }
        seen.push(wrapped);
        true
    });
    for text in repeated {
        let found = later.notices.iter().position(|notice| {
            notice.event == HookEvent::SessionStart
                && notice.kind == HookNoticeKind::Context
                && notice.text == text
        });
        if let Some(position) = found {
            later.notices.remove(position);
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "hooks_tests.rs"]
mod tests;
