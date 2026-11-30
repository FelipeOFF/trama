//! O catálogo de skills (I10, I12, I22 do grill do M4b): as pastas com `SKILL.md` das pastas de
//! skills pessoais e do projeto, o frontmatter de cada uma e a listagem para o modelo.
//!
//! As pastas vêm de uma setting, numa lista só: uma pasta com caminho absoluto ou com `~` é
//! pessoal, e uma relativa é do projeto, procurada na raiz do checkout e na de cada repositório
//! dele. Num nome repetido, a skill do projeto vence a pessoal, e dentro de cada nível vale a ordem
//! da lista e, numa mesma pasta, a dos caminhos. A mesma pasta real achada por dois caminhos conta
//! uma vez. O nome vem do frontmatter, com o nome da pasta como padrão, e a descrição, com a
//! primeira linha do corpo como padrão.
//!
//! A busca segue symlinks, mas, como nas instruções (H34 do grill do M4), uma pasta ou um
//! `SKILL.md` do projeto cujo caminho real fica fora da raiz onde foi achado não entra; as
//! pessoais seguem symlinks para qualquer destino.
//!
//! As skills e os commands dos plugins habilitados entram com o nome do plugin na frente,
//! `plugin:nome` ([`Catalog::add_plugins`]), e não disputam o nome com as outras.
//!
//! O que está errado num `SKILL.md` vira um [`SkillProblem`], sem derrubar as outras skills: um
//! frontmatter que não vale deixa a skill sem campos, e um arquivo grande demais ou que não é texto
//! fica de fora.

mod arguments;
mod frontmatter;
mod listing;
mod scan;

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::plugins::PluginCommand;
use crate::{Homes, Plugin, PluginProblem};
use scan::Scan;

pub use listing::MAX_DESCRIPTION_CHARS;
pub use scan::MAX_DIRECTORIES;

/// O arquivo que faz de uma pasta uma skill.
pub const SKILL_FILE: &str = "SKILL.md";

/// O maior `SKILL.md` que o catálogo lê, como na referência: 100 KiB.
pub const MAX_SKILL_BYTES: u64 = 100 * 1024;

/// As pastas de skills do padrão (I22): as pessoais da referência e do Claude Code, e as do
/// projeto do Trama, da referência e do Claude Code.
pub const DEFAULT_DIRECTORIES: [&str; 5] = [
    "~/.agents/skills",
    "~/.claude/skills",
    ".trama/skills",
    ".agents/skills",
    ".claude/skills",
];

/// The name of the land skill Trama ships (L16), which the Merge button runs when no skill of the
/// person or the project has the role.
pub const BUILTIN_LAND_SKILL: &str = "trama-land";

/// The text of the built-in land skill.
const BUILTIN_LAND_TEXT: &str = include_str!("skills/land/SKILL.md");

/// O tamanho mais longo de um nome de skill na regra do Claude Code.
const MAX_NAME_CHARS: usize = 64;

/// Uma pasta de skills da setting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillDirectory {
    /// Uma pasta pessoal, pelo caminho absoluto.
    Personal(PathBuf),
    /// Uma pasta do projeto, relativa à raiz do checkout e à de cada repositório dele.
    Project(PathBuf),
}

impl SkillDirectory {
    /// A pasta de uma entrada da setting: com `~` ou `~/` no começo trocados pelo HOME, ou com
    /// caminho absoluto, pessoal; senão, do projeto. Sem HOME, uma entrada com `~` não vale.
    pub fn parse(homes: Option<&Homes>, entry: &str) -> Option<Self> {
        let path = match homes {
            Some(homes) => homes.expand(entry),
            None if entry == "~" || entry.starts_with("~/") => return None,
            None => PathBuf::from(entry),
        };
        Some(if path.is_absolute() {
            Self::Personal(path)
        } else {
            Self::Project(path)
        })
    }

    /// As pastas de todas as entradas da setting, na ordem dela.
    pub fn all<S: AsRef<str>>(homes: Option<&Homes>, entries: &[S]) -> Vec<Self> {
        entries
            .iter()
            .filter_map(|entry| Self::parse(homes, entry.as_ref()))
            .collect()
    }
}

/// De onde veio uma skill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SkillSource {
    /// De uma pasta pessoal.
    Personal,
    /// De uma pasta do projeto.
    Project,
    /// De um plugin habilitado do Claude Code: uma skill ou um command dele.
    Plugin,
    /// Shipped inside Trama, such as the built-in land skill (L16).
    Builtin,
}

impl SkillSource {
    /// O nome da origem, como o modelo e a pessoa o leem.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Personal => "personal",
            Self::Project => "project",
            Self::Plugin => "plugin",
            Self::Builtin => "builtin",
        }
    }
}

/// The role a skill has in the app, from `metadata.trama-action` in its frontmatter (L23).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SkillAction {
    /// The skill the Merge button runs: it lands the thread's changes (`trama-action: land`).
    Land,
}

impl SkillAction {
    /// The role of a `trama-action` value, if it is known.
    pub fn parse(value: &str) -> Option<Self> {
        (value == "land").then_some(Self::Land)
    }
}

/// Uma skill do catálogo.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Skill {
    /// O nome com que o modelo e a pessoa a invocam.
    pub name: String,
    /// O `description` do frontmatter ou, sem ele, a primeira linha do corpo.
    pub description: String,
    pub when_to_use: Option<String>,
    pub argument_hint: Option<String>,
    /// Os nomes dos argumentos posicionais, para o corpo citar como `$nome`.
    pub arguments: Vec<String>,
    /// Se a pessoa pode invocá-la por `/nome` (`user-invocable`, ligado por padrão).
    pub user_invocable: bool,
    /// Se o modelo pode invocá-la e a vê na listagem: o contrário de `disable-model-invocation`.
    pub model_invocable: bool,
    /// O `hooks` do frontmatter, como veio, que passa a valer quando a skill é invocada.
    pub hooks: Option<Value>,
    /// The role `metadata.trama-action` gives the skill in the app, if any.
    pub action: Option<SkillAction>,
    /// O texto depois do frontmatter, sem as linhas em branco das pontas.
    pub body: String,
    /// O `SKILL.md`, pelo caminho em que foi achado.
    pub file: PathBuf,
    pub source: SkillSource,
}

impl Skill {
    /// A pasta da skill, de onde valem os caminhos que o corpo cita.
    pub fn dir(&self) -> &Path {
        self.file.parent().unwrap_or(&self.file)
    }

    /// A descrição com o `when_to_use`, numa linha, como a listagem a mostra.
    pub fn summary(&self) -> String {
        listing::summary(self)
    }

    /// O corpo da skill invocada por `/nome args`, com os argumentos `args`, como a pessoa os
    /// escreveu, no lugar de `$ARGUMENTS`, `$ARGUMENTS[N]`, `$N` e dos nomes de `arguments`.
    pub fn with_arguments(&self, args: &str) -> String {
        arguments::substitute(&self.body, args, &self.arguments)
    }
}

/// Os argumentos de um `/nome args` em palavras, como no `$N` do corpo de uma skill: as aspas e a
/// barra do shell agrupam e guardam o texto.
pub fn split_arguments(args: &str) -> Vec<String> {
    arguments::split(args)
}

/// Algo errado numa pasta de skills ou num `SKILL.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillProblem {
    /// O arquivo ou a pasta do problema.
    pub path: PathBuf,
    pub message: String,
}

impl SkillProblem {
    fn new(path: &Path, message: impl Into<String>) -> Self {
        Self {
            path: path.to_path_buf(),
            message: message.into(),
        }
    }
}

impl From<PluginProblem> for SkillProblem {
    fn from(problem: PluginProblem) -> Self {
        let message = match &problem.plugin {
            Some(plugin) => format!("no plugin `{plugin}`, {}", problem.message),
            None => problem.message,
        };
        Self {
            path: problem.path,
            message,
        }
    }
}

impl fmt::Display for SkillProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.path.display(), self.message)
    }
}

/// As skills que valem, uma por nome, em ordem de nome, e os problemas achados ao lê-las.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Catalog {
    skills: Vec<Skill>,
    problems: Vec<SkillProblem>,
}

impl Catalog {
    /// Lê as skills das pastas, com as do projeto procuradas em cada raiz, na ordem das raízes,
    /// e limitadas ao caminho real dentro dela.
    pub fn load(directories: &[SkillDirectory], roots: &[&Path]) -> Self {
        let mut scan = Scan::default();
        let mut seen_roots = HashSet::new();
        let roots: Vec<&Path> = roots
            .iter()
            .copied()
            .filter(|root| seen_roots.insert(*root))
            .collect();
        let project = roots.iter().flat_map(|root| {
            let root = *root;
            directories
                .iter()
                .filter_map(move |directory| match directory {
                    SkillDirectory::Project(path) => Some((root, root.join(path))),
                    SkillDirectory::Personal(_) => None,
                })
        });
        let project: Vec<(SkillSource, PathBuf, Option<&Path>)> = project
            .map(|(root, dir)| (SkillSource::Project, dir, Some(root)))
            .collect();
        let personal = directories.iter().filter_map(|directory| match directory {
            SkillDirectory::Personal(path) => Some((SkillSource::Personal, path.clone(), None)),
            SkillDirectory::Project(_) => None,
        });
        let mut catalog = Self::default();
        let mut names = HashSet::new();
        for (source, dir, boundary) in project.into_iter().chain(personal) {
            for file in scan.files(&dir, boundary) {
                if let Some(skill) = catalog.read(source, file)
                    && names.insert(skill.name.clone())
                {
                    catalog.skills.push(skill);
                }
            }
        }
        catalog.problems.append(&mut scan.problems);
        catalog.skills.sort_by(|a, b| a.name.cmp(&b.name));
        catalog
    }

    /// Adds a skill Trama ships, in name order. It takes the place of a skill with the same name,
    /// as the reference looks its built-in skills up first.
    pub fn add_builtin(&mut self, skill: Skill) {
        self.skills.retain(|known| known.name != skill.name);
        self.skills.push(skill);
        self.skills.sort_by(|a, b| a.name.cmp(&b.name));
    }

    /// As skills, em ordem de nome.
    pub fn skills(&self) -> &[Skill] {
        &self.skills
    }

    /// A skill com este nome.
    pub fn get(&self, name: &str) -> Option<&Skill> {
        self.skills.iter().find(|skill| skill.name == name)
    }

    /// The skills the Merge button can run: those marked `trama-action: land`, in name order.
    pub fn land_skills(&self) -> impl Iterator<Item = &Skill> {
        self.skills
            .iter()
            .filter(|skill| skill.action == Some(SkillAction::Land))
    }

    /// O que estava errado nas pastas e nos arquivos, na ordem em que foi achado.
    pub fn problems(&self) -> &[SkillProblem] {
        &self.problems
    }

    /// O bloco `<available_skills>` das skills que o modelo pode invocar, dentro de `budget`
    /// caracteres: as descrições das menos invocadas segundo `invocations` saem primeiro, e os
    /// nomes ficam todos. `None` quando o modelo não pode invocar nenhuma.
    pub fn listing(&self, budget: usize, invocations: &HashMap<String, u64>) -> Option<String> {
        listing::listing(&self.skills, budget, invocations)
    }

    /// Soma ao catálogo as skills e os commands de cada plugin, com o nome do plugin na frente,
    /// `plugin:nome`, e `${CLAUDE_PLUGIN_ROOT}` e `${CLAUDE_PLUGIN_DATA}` trocados no corpo e nos
    /// hooks do frontmatter. Num nome repetido dentro do plugin, a skill vence o command. As
    /// skills seguem symlinks só para dentro da pasta do plugin.
    pub fn add_plugins<'a>(&mut self, plugins: impl IntoIterator<Item = &'a Plugin>) {
        let mut scan = Scan::default();
        let mut names: HashSet<String> =
            self.skills.iter().map(|skill| skill.name.clone()).collect();
        for plugin in plugins {
            let (directories, problems) = plugin.skill_directories();
            self.problems
                .extend(problems.into_iter().map(SkillProblem::from));
            let files: Vec<PathBuf> = directories
                .iter()
                .flat_map(|dir| scan.files(dir, Some(&plugin.root)))
                .collect();
            let skills = files.into_iter().filter_map(|file| {
                let name =
                    (file.parent() == Some(plugin.root.as_path())).then(|| plugin.name.clone());
                self.read_named(SkillSource::Plugin, file, name)
            });
            let skills: Vec<Skill> = skills.collect();
            let (commands, problems) = plugin.commands();
            self.problems
                .extend(problems.into_iter().map(SkillProblem::from));
            let commands: Vec<Skill> = commands
                .into_iter()
                .filter_map(|command| self.command(command))
                .collect();
            for skill in skills.into_iter().chain(commands) {
                let skill = of_plugin(plugin, skill);
                if names.insert(skill.name.clone()) {
                    self.skills.push(skill);
                }
            }
        }
        self.problems.append(&mut scan.problems);
        self.skills.sort_by(|a, b| a.name.cmp(&b.name));
    }

    /// A skill de um command de plugin: o nome do command, sem o `name` do frontmatter, e a
    /// descrição e a dica de argumentos do manifesto por cima das do arquivo.
    fn command(&mut self, command: PluginCommand) -> Option<Skill> {
        let text = match command.content {
            Some(content) => content,
            None => self.contents(&command.file)?,
        };
        let mut skill = self.parse(
            SkillSource::Plugin,
            command.file,
            &text,
            Naming::Fixed(command.name),
        );
        if let Some(description) = command.description {
            skill.description = description;
        }
        if command.argument_hint.is_some() {
            skill.argument_hint = command.argument_hint;
        }
        Some(skill)
    }

    /// A skill de um `SKILL.md`, ou `None` com um problema quando ele não pode ser lido.
    fn read(&mut self, source: SkillSource, file: PathBuf) -> Option<Skill> {
        self.read_named(source, file, None)
    }

    /// A skill de um `SKILL.md`, com `name` no lugar do nome da pasta quando o frontmatter não diz
    /// o nome.
    fn read_named(
        &mut self,
        source: SkillSource,
        file: PathBuf,
        name: Option<String>,
    ) -> Option<Skill> {
        let text = self.contents(&file)?;
        let name = name.unwrap_or_else(|| {
            file.parent()
                .and_then(Path::file_name)
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        Some(self.parse(source, file, &text, Naming::Default(name)))
    }

    /// O texto do arquivo, ou `None` com um problema.
    fn contents(&mut self, file: &Path) -> Option<String> {
        contents(file)
            .map_err(|message| self.problems.push(SkillProblem::new(file, message)))
            .ok()
    }

    /// A skill do texto de um `SKILL.md` ou de um command.
    fn parse(&mut self, source: SkillSource, file: PathBuf, text: &str, naming: Naming) -> Skill {
        let parsed = frontmatter::parse(text);
        let fields = parsed.fields;
        let name = match naming {
            Naming::Default(folder) => fields.name.unwrap_or(folder),
            Naming::Fixed(name) => name,
        };
        let mut problems = parsed.problems;
        if !follows_name_rule(&name) {
            problems.push(format!(
                "o nome `{name}` foge da regra do Claude Code: até {MAX_NAME_CHARS} letras \
                 minúsculas, números e hífens"
            ));
        }
        self.problems.extend(
            problems
                .into_iter()
                .map(|message| SkillProblem::new(&file, message)),
        );
        Skill {
            name,
            description: fields
                .description
                .unwrap_or_else(|| first_line(&parsed.body)),
            when_to_use: fields.when_to_use,
            argument_hint: fields.argument_hint,
            arguments: fields.arguments,
            user_invocable: fields.user_invocable.unwrap_or(true),
            model_invocable: !fields.disable_model_invocation.unwrap_or(false),
            hooks: fields.hooks,
            action: fields.action,
            body: parsed.body,
            file,
            source,
        }
    }
}

/// The land skill Trama ships (L16, L60).
///
/// It commits, pushes, opens a pull request, waits for CI and merges the pull request into the
/// target, ending with the `<land-result>` block. The Merge button runs it when no skill of the
/// catalog has the role.
pub fn builtin_land_skill() -> Skill {
    builtin_skill(BUILTIN_LAND_SKILL, BUILTIN_LAND_TEXT)
}

/// A skill Trama ships, from the text of its `SKILL.md`, under the name. It has no folder on disk,
/// so its file is `<trama>/skills/<name>/SKILL.md`.
pub fn builtin_skill(name: &str, text: &str) -> Skill {
    let mut catalog = Catalog::default();
    catalog.parse(
        SkillSource::Builtin,
        PathBuf::from(format!("<trama>/skills/{name}/SKILL.md")),
        text,
        Naming::Fixed(name.to_owned()),
    )
}

/// De onde vem o nome de uma skill.
enum Naming {
    /// O `name` do frontmatter, com este nome quando ele falta.
    Default(String),
    /// Este nome, como num command, que ignora o `name` do frontmatter.
    Fixed(String),
}

/// A skill com o nome do plugin na frente e as variáveis dele trocadas no corpo e nos hooks.
fn of_plugin(plugin: &Plugin, mut skill: Skill) -> Skill {
    skill.name = format!("{}:{}", plugin.name, skill.name);
    skill.body = plugin.expand(&skill.body);
    skill.hooks = skill.hooks.map(|hooks| plugin.expand_hooks(hooks));
    skill
}

/// O texto do arquivo, ou o motivo de ele ficar de fora.
fn contents(file: &Path) -> Result<String, String> {
    let size = fs::metadata(file)
        .map_err(|error| format!("não foi possível ler o arquivo: {error}"))?
        .len();
    if size > MAX_SKILL_BYTES {
        return Err(format!(
            "o arquivo passa de {MAX_SKILL_BYTES} bytes, e a skill ficou de fora"
        ));
    }
    let bytes =
        fs::read(file).map_err(|error| format!("não foi possível ler o arquivo: {error}"))?;
    String::from_utf8(bytes)
        .map_err(|_| "o arquivo não é texto UTF-8, e a skill ficou de fora".to_owned())
}

fn first_line(body: &str) -> String {
    body.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned()
}

fn follows_name_rule(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_NAME_CHARS
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

#[cfg(test)]
#[path = "skills_tests.rs"]
mod tests;
