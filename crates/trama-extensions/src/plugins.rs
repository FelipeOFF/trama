//! Os plugins do Claude Code (I06, I14, I15 e I53 do grill do M4b).
//!
//! O Trama não instala nada: lê o `installed_plugins.json` de `~/.claude/plugins`, onde o Claude
//! Code registra cada instalação com a pasta dela no `cache/`, e carrega os plugins habilitados.
//! O `enabledPlugins` se soma chave a chave, do que vale menos para o que vale mais: o
//! `defaultEnabled` do manifesto, o `~/.claude/settings.json`, o `.claude/settings.json` e o
//! `.claude/settings.local.json` do checkout e, por cima, as settings do Trama, como a camada de
//! flag do Claude Code. Assim, um `false` nas settings do Trama desliga um plugin só no Trama.
//!
//! De cada plugin, o Trama lê os hooks do `hooks/hooks.json` e da chave `hooks` do manifesto, com
//! `${CLAUDE_PLUGIN_ROOT}` e `${CLAUDE_PLUGIN_DATA}` trocados no `command` e nos `args`. Os hooks
//! rodam com essas duas variáveis no ambiente, e a chave de cada um (I47) já vê o comando trocado:
//! o mesmo script em dois plugins são dois hooks.
//!
//! Cada opção do `userConfig` vai aos hooks em `CLAUDE_PLUGIN_OPTION_<KEY>`, e o
//! `${user_config.KEY}` é trocado nos `args`, com o valor não sensível que o Claude Code guardou;
//! uma opção sensível fica vazia, com um aviso.
//!
//! As skills e os commands do plugin entram no catálogo de skills como `plugin:nome`, com as
//! mesmas variáveis trocadas no corpo, menos as opções sensíveis; os agents ficam de fora.
//!
//! O que está errado num plugin vira um [`PluginProblem`] e deixa de fora só a parte errada; um
//! manifesto que não vale deixa o plugin inteiro de fora, como no Claude Code.

mod components;
mod installed;
mod options;

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::{Map, Value};

use crate::{Catalog, ClaudeSettings, Homes, claude_code};

pub use components::PluginCommand;
pub use installed::FILE as INSTALLED_FILE;
pub use options::PluginOption;

/// O manifesto, relativo à raiz do plugin.
pub const MANIFEST: &str = ".claude-plugin/plugin.json";

/// O arquivo de hooks do padrão, relativo à raiz do plugin.
pub const HOOKS_FILE: &str = "hooks/hooks.json";

/// Os plugins que o Claude Code instalou e que valem num checkout, ligados ou não, em ordem de id,
/// e o que estava errado no registro das instalações e nos manifestos.
#[derive(Debug, Clone, Default)]
pub struct Plugins {
    plugins: Vec<Plugin>,
    problems: Vec<PluginProblem>,
}

/// Um plugin instalado.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Plugin {
    /// O id do Claude Code, `nome@marketplace`, que o `enabledPlugins` usa.
    pub id: String,
    /// O nome com que os componentes entram: o `name` do manifesto, ou o nome do id sem ele.
    pub name: String,
    pub version: Option<String>,
    /// A pasta da versão instalada: o `CLAUDE_PLUGIN_ROOT`.
    pub root: PathBuf,
    /// A pasta de dados que sobrevive às atualizações, `~/.claude/plugins/data/<id>`: o
    /// `CLAUDE_PLUGIN_DATA`.
    pub data: PathBuf,
    /// Se o plugin está habilitado.
    pub enabled: bool,
    /// O arquivo cujo `enabledPlugins` decidiu; `None` quando valeu o `defaultEnabled` do
    /// manifesto.
    pub decided_in: Option<PathBuf>,
    /// As opções do `userConfig`, na ordem do manifesto.
    pub options: Vec<PluginOption>,
    /// Os blocos `hooks` do plugin, cada um com o arquivo de onde veio e com as variáveis do
    /// plugin já trocadas.
    pub hooks: Vec<(PathBuf, Value)>,
    /// O que ficou de fora do plugin.
    pub problems: Vec<PluginProblem>,
    manifest: Map<String, Value>,
}

/// Algo errado num plugin ou no registro das instalações, que ficou de fora.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginProblem {
    /// O id do plugin; `None` num problema do registro inteiro.
    pub plugin: Option<String>,
    /// O arquivo ou a pasta do problema.
    pub path: PathBuf,
    pub message: String,
}

impl PluginProblem {
    fn new(plugin: Option<&str>, path: &Path, message: impl Into<String>) -> Self {
        Self {
            plugin: plugin.map(str::to_owned),
            path: path.to_path_buf(),
            message: message.into(),
        }
    }
}

impl fmt::Display for PluginProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(plugin) = &self.plugin {
            write!(formatter, "plugin `{plugin}`, ")?;
        }
        write!(formatter, "{}: {}", self.path.display(), self.message)
    }
}

impl Plugins {
    /// Os plugins instalados para o checkout em `checkout`, ou só os do usuário sem ele, com o
    /// `enabledPlugins` dos arquivos do Claude Code e o das settings do Trama, `trama`, do arquivo
    /// que vale menos para o que vale mais.
    pub fn read(
        homes: &Homes,
        checkout: Option<&Path>,
        claude: &ClaudeSettings,
        trama: &[(PathBuf, Value)],
    ) -> Self {
        let (installs, mut problems) = installed::read(&homes.claude_plugins(), checkout);
        let mut layers = claude.enabled_plugins();
        layers.extend(trama.iter().map(|(file, value)| (file.as_path(), value)));
        let mut plugins = Vec::new();
        for install in installs {
            let saved = claude.plugin_options(&install.id);
            match Plugin::load(homes, install, &layers, saved) {
                Ok(plugin) => plugins.push(plugin),
                Err(problem) => problems.push(problem),
            }
        }
        Self { plugins, problems }
    }

    /// Todos os plugins, ligados ou não, em ordem de id.
    pub fn all(&self) -> &[Plugin] {
        &self.plugins
    }

    /// Os plugins habilitados, em ordem de id.
    pub fn enabled(&self) -> impl Iterator<Item = &Plugin> {
        self.plugins.iter().filter(|plugin| plugin.enabled)
    }

    /// O que estava errado no registro e nos manifestos, que deixou plugins de fora.
    pub fn problems(&self) -> &[PluginProblem] {
        &self.problems
    }
}

impl Plugin {
    fn load(
        homes: &Homes,
        install: installed::Install,
        layers: &[(&Path, &Value)],
        saved: Option<&Map<String, Value>>,
    ) -> Result<Self, PluginProblem> {
        let installed::Install { id, root, version } = install;
        if !root.is_dir() {
            return Err(PluginProblem::new(
                Some(&id),
                &root,
                "a pasta da instalação não existe, e o plugin fica de fora",
            ));
        }
        let manifest_file = root.join(MANIFEST);
        let manifest = claude_code::read(&manifest_file)
            .map_err(|message| {
                PluginProblem::new(
                    Some(&id),
                    &manifest_file,
                    format!("{message}, e o plugin fica de fora"),
                )
            })?
            .unwrap_or_default();
        let name = manifest
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .map_or_else(|| id_name(&id).to_owned(), str::to_owned);
        let (enabled, decided_in) = enablement(&id, &manifest, layers);
        let mut plugin = Self {
            data: homes.claude_plugins().join("data").join(data_folder(&id)),
            id,
            name,
            version,
            root,
            enabled,
            decided_in,
            options: options::read(&manifest, saved),
            hooks: Vec::new(),
            problems: Vec::new(),
            manifest,
        };
        let sensitive: Vec<String> = plugin
            .options
            .iter()
            .filter(|option| option.sensitive)
            .map(|option| option.key.clone())
            .collect();
        for key in sensitive {
            plugin.problem(
                &manifest_file,
                format!(
                    "a opção sensível `{key}` fica vazia, porque o Trama não lê o cofre do \
                     sistema onde o Claude Code a guarda"
                ),
            );
        }
        plugin.read_hooks();
        Ok(plugin)
    }

    /// As variáveis com que os hooks do plugin rodam, além das da sessão: a raiz e a pasta de
    /// dados, com os nomes do Claude Code e os equivalentes do Trama, e uma por opção.
    pub fn environment(&self) -> Vec<(OsString, OsString)> {
        let (root, data) = (self.root.as_os_str(), self.data.as_os_str());
        let mut environment: Vec<(OsString, OsString)> = vec![
            ("CLAUDE_PLUGIN_ROOT".into(), root.to_owned()),
            ("CLAUDE_PLUGIN_DATA".into(), data.to_owned()),
            ("TRAMA_PLUGIN_ROOT".into(), root.to_owned()),
            ("TRAMA_PLUGIN_DATA".into(), data.to_owned()),
        ];
        environment.extend(
            self.options
                .iter()
                .map(|option| (option.variable().into(), option.value.clone().into())),
        );
        environment
    }

    /// O texto do corpo de uma skill ou de um command do plugin, com `${CLAUDE_PLUGIN_ROOT}`,
    /// `${CLAUDE_PLUGIN_DATA}` e o `${user_config.KEY}` de cada opção não sensível trocados.
    pub fn expand(&self, text: &str) -> String {
        self.with_options(&self.with_paths(text), false)
    }

    /// O texto com `${CLAUDE_PLUGIN_ROOT}` e `${CLAUDE_PLUGIN_DATA}` trocados pelas pastas.
    fn with_paths(&self, text: &str) -> String {
        text.replace("${CLAUDE_PLUGIN_ROOT}", &self.root.display().to_string())
            .replace("${CLAUDE_PLUGIN_DATA}", &self.data.display().to_string())
    }

    /// O texto com o `${user_config.KEY}` de cada opção trocado pelo valor, e o das sensíveis só
    /// com `sensitive`.
    fn with_options(&self, text: &str, sensitive: bool) -> String {
        self.options
            .iter()
            .filter(|option| sensitive || !option.sensitive)
            .fold(text.to_owned(), |text, option| {
                text.replace(&option.placeholder(), &option.value)
            })
    }

    /// Quantos hooks valem nos blocos do plugin.
    pub fn hook_count(&self) -> usize {
        self.hooks
            .iter()
            .map(|(_, hooks)| trama_hooks::parse(hooks).hooks.len())
            .sum()
    }

    /// Os nomes das skills e dos commands do plugin, `plugin:nome`, como o catálogo os veria.
    pub fn skill_names(&self) -> Vec<String> {
        let mut catalog = Catalog::default();
        catalog.add_plugins([self]);
        catalog
            .skills()
            .iter()
            .map(|skill| skill.name.clone())
            .collect()
    }

    fn manifest_file(&self) -> PathBuf {
        self.root.join(MANIFEST)
    }

    fn problem(&mut self, path: &Path, message: impl Into<String>) {
        self.problems
            .push(PluginProblem::new(Some(&self.id), path, message));
    }

    /// Os hooks do `hooks/hooks.json` e da chave `hooks` do manifesto, que se somam.
    fn read_hooks(&mut self) {
        let default = self.root.join(HOOKS_FILE);
        if default.exists() {
            self.hooks_file(&default);
        }
        match self.manifest.get("hooks").cloned() {
            None | Some(Value::Null) => {}
            Some(Value::Array(entries)) => {
                for entry in &entries {
                    self.hooks_entry(entry);
                }
            }
            Some(entry) => self.hooks_entry(&entry),
        }
    }

    /// Uma entrada da chave `hooks` do manifesto: o caminho de um arquivo de hooks ou o mapa de
    /// eventos.
    fn hooks_entry(&mut self, entry: &Value) {
        let manifest = self.manifest_file();
        match entry {
            Value::String(path) => match self.component(path) {
                Ok(file) => self.hooks_file(&file),
                Err(reason) => self.problem(
                    &manifest,
                    format!(
                        "o caminho `{path}` do `hooks` {reason}, e os hooks dele ficam de fora"
                    ),
                ),
            },
            Value::Object(_) => {
                let hooks = self.expand_hooks(entry.clone());
                self.hooks.push((manifest, hooks));
            }
            _ => self.problem(
                &manifest,
                "o `hooks` precisa ser um caminho, um objeto ou uma lista deles, e fica de fora",
            ),
        }
    }

    /// Um arquivo de hooks: o mapa de eventos dentro de uma chave `hooks`.
    fn hooks_file(&mut self, file: &Path) {
        match claude_code::read(file) {
            Ok(Some(mut values)) => match values.remove("hooks") {
                Some(hooks) => {
                    let hooks = self.expand_hooks(hooks);
                    self.hooks.push((file.to_path_buf(), hooks));
                }
                None => self.problem(
                    file,
                    "falta a chave `hooks` com os eventos, e os hooks do arquivo ficam de fora",
                ),
            },
            Ok(None) => {}
            Err(message) => self.problem(
                file,
                format!("{message}, e os hooks do arquivo ficam de fora"),
            ),
        }
    }

    /// O bloco `hooks` com as pastas do plugin trocadas no `command` e nos `args` de cada hook, e
    /// as opções só nos `args`, onde nenhum shell lê o valor, como os do frontmatter de uma skill
    /// do plugin.
    pub fn expand_hooks(&self, mut hooks: Value) -> Value {
        let handlers = hooks
            .as_object_mut()
            .into_iter()
            .flat_map(|events| events.values_mut())
            .filter_map(Value::as_array_mut)
            .flatten()
            .filter_map(|group| group.get_mut("hooks"))
            .filter_map(Value::as_array_mut)
            .flatten()
            .filter_map(Value::as_object_mut);
        for handler in handlers {
            if let Some(Value::String(command)) = handler.get_mut("command") {
                *command = self.with_paths(command);
            }
            if let Some(Value::Array(args)) = handler.get_mut("args") {
                for arg in args {
                    if let Value::String(text) = arg {
                        *text = self.with_options(&self.with_paths(text), true);
                    }
                }
            }
        }
        hooks
    }

    /// O caminho de um componente que o manifesto cita: relativo à raiz, começando por `./`, e
    /// com o caminho real dentro dela. O erro diz por que ele não vale.
    fn component(&self, path: &str) -> Result<PathBuf, &'static str> {
        let relative = Path::new(path.strip_prefix("./").ok_or("não começa por `./`")?);
        if relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
        {
            return Err("sai da pasta do plugin");
        }
        let file = self.root.join(relative);
        let real = fs::canonicalize(&file).map_err(|_| "não existe")?;
        let root = fs::canonicalize(&self.root).unwrap_or_else(|_| self.root.clone());
        if real.starts_with(root) {
            Ok(file)
        } else {
            Err("sai da pasta do plugin")
        }
    }
}

/// Se o plugin está habilitado e o arquivo que decidiu: o `enabledPlugins` do arquivo que vale
/// mais entre os que citam o id, senão o `defaultEnabled` do manifesto, que liga por padrão.
fn enablement(
    id: &str,
    manifest: &Map<String, Value>,
    layers: &[(&Path, &Value)],
) -> (bool, Option<PathBuf>) {
    layers
        .iter()
        .rev()
        .find_map(|(file, enabled)| {
            enabled
                .get(id)
                .and_then(Value::as_bool)
                .map(|enabled| (enabled, Some(file.to_path_buf())))
        })
        .unwrap_or_else(|| {
            let default = manifest.get("defaultEnabled").and_then(Value::as_bool);
            (default.unwrap_or(true), None)
        })
}

/// O nome do id `nome@marketplace`, sem o marketplace.
fn id_name(id: &str) -> &str {
    id.split_once('@').map_or(id, |(name, _)| name)
}

/// A pasta de dados do plugin, como o Claude Code a nomeia: o id com tudo fora de letras, dígitos,
/// `_` e `-` trocado por `-`.
fn data_folder(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}
