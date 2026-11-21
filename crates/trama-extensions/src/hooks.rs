//! As fontes dos hooks (I05, I13 do grill do M4b).
//!
//! O bloco `hooks` de cada arquivo de settings do Trama, da instância e do workspace, dos
//! arquivos de settings do Claude Code ([`crate::claude_code`]), dos plugins habilitados
//! ([`crate::plugins`]) e do frontmatter de cada skill invocada na thread. Os hooks das fontes se
//! somam: uma fonte acrescenta hooks aos das outras, em vez de substituí-los, como no Claude Code.

use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;

use serde_json::Value;
use trama_hooks::{Hook, HttpPolicy, Provenance};

use crate::Plugin;

/// Onde um hook foi declarado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookOrigin {
    /// O `settings.json` da instância do Trama.
    Instance(PathBuf),
    /// O `.trama/settings.json` do workspace.
    Workspace(PathBuf),
    /// O `~/.claude/settings.json` da pessoa.
    ClaudeUser(PathBuf),
    /// O `.claude/settings.json` do checkout.
    ClaudeProject(PathBuf),
    /// O `.claude/settings.local.json` do checkout.
    ClaudeLocal(PathBuf),
    /// Um plugin habilitado do Claude Code: o id dele e o arquivo do bloco, o `hooks/hooks.json`,
    /// outro arquivo que o manifesto cita ou o próprio manifesto.
    Plugin { id: String, file: PathBuf },
    /// O frontmatter de uma skill invocada na thread: o `SKILL.md`, a invocação que registrou
    /// os hooks dele e se a skill é do projeto, com o arquivo dentro do checkout.
    Skill {
        file: PathBuf,
        invocation: i64,
        project: bool,
    },
}

impl HookOrigin {
    /// O arquivo de onde o hook veio.
    pub const fn file(&self) -> &PathBuf {
        match self {
            Self::Instance(file)
            | Self::Workspace(file)
            | Self::ClaudeUser(file)
            | Self::ClaudeProject(file)
            | Self::ClaudeLocal(file)
            | Self::Plugin { file, .. }
            | Self::Skill { file, .. } => file,
        }
    }

    /// De onde vem a fonte: chegam com o checkout o `.trama/settings.json` do workspace, o
    /// `.claude/` do checkout e as skills do projeto. As outras são pessoais: as settings da
    /// instância, o `~/.claude/settings.json`, os plugins que a pessoa instalou e as skills
    /// pessoais.
    pub const fn provenance(&self) -> Provenance {
        match self {
            Self::Workspace(_) | Self::ClaudeProject(_) | Self::ClaudeLocal(_) => {
                Provenance::Checkout
            }
            Self::Skill { project: true, .. } => Provenance::Checkout,
            Self::Instance(_)
            | Self::ClaudeUser(_)
            | Self::Plugin { .. }
            | Self::Skill { project: false, .. } => Provenance::Personal,
        }
    }

    /// O nome estável da fonte: `instance`, `workspace`, `claude_user`, `claude_project`,
    /// `claude_local`, `plugin` ou `skill`.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Instance(_) => "instance",
            Self::Workspace(_) => "workspace",
            Self::ClaudeUser(_) => "claude_user",
            Self::ClaudeProject(_) => "claude_project",
            Self::ClaudeLocal(_) => "claude_local",
            Self::Plugin { .. } => "plugin",
            Self::Skill { .. } => "skill",
        }
    }
}

/// Um hook com a fonte de onde ele veio.
#[derive(Debug, Clone)]
pub struct SourcedHook {
    pub hook: Hook,
    pub origin: HookOrigin,
    /// A posição do hook entre os que valem no bloco `hooks` de onde ele veio, na ordem do
    /// bloco: o que um hook `once` gasto grava.
    pub position: usize,
}

/// Um hook de uma fonte que não vale e ficou de fora.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookProblem {
    pub origin: HookOrigin,
    pub problem: trama_hooks::Problem,
}

impl fmt::Display for HookProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "o hook `{}` em {} não vale e fica de fora: {}",
            self.problem.at,
            self.origin.file().display(),
            self.problem.message
        )
    }
}

/// Os hooks que valem: os de todas as fontes, na ordem em que foram somados, e o que as fontes
/// deixam os hooks `http` fazer.
#[derive(Debug, Clone, Default)]
pub struct HookCatalog {
    hooks: Vec<SourcedHook>,
    http: HttpPolicy,
}

impl HookCatalog {
    /// Limita os hooks `http` do catálogo ao que as fontes deixam.
    pub fn restrict_http(&mut self, policy: HttpPolicy) {
        self.http = policy;
    }

    /// O que as fontes deixam os hooks `http` fazer.
    pub const fn http_policy(&self) -> &HttpPolicy {
        &self.http
    }

    /// Soma os hooks do bloco `hooks` de uma fonte e devolve os problemas do que ficou de fora.
    pub fn add(&mut self, origin: &HookOrigin, hooks: &Value) -> Vec<HookProblem> {
        self.add_except(origin, hooks, &[])
    }

    /// Soma os hooks do bloco `hooks` de uma fonte, menos os das posições `spent`, como os hooks
    /// `once` de uma skill que já saíram, e devolve os problemas do que ficou de fora.
    pub fn add_except(
        &mut self,
        origin: &HookOrigin,
        hooks: &Value,
        spent: &[usize],
    ) -> Vec<HookProblem> {
        self.extend(origin, hooks, spent, &[])
    }

    /// Soma os hooks de cada bloco do plugin, que rodam com as variáveis dele, e devolve os
    /// problemas do que ficou de fora.
    pub fn add_plugin(&mut self, plugin: &Plugin) -> Vec<HookProblem> {
        let environment = plugin.environment();
        let mut problems = Vec::new();
        for (file, hooks) in &plugin.hooks {
            let origin = HookOrigin::Plugin {
                id: plugin.id.clone(),
                file: file.clone(),
            };
            problems.extend(self.extend(&origin, hooks, &[], &environment));
        }
        problems
    }

    fn extend(
        &mut self,
        origin: &HookOrigin,
        hooks: &Value,
        spent: &[usize],
        environment: &[(OsString, OsString)],
    ) -> Vec<HookProblem> {
        let parsed = trama_hooks::parse(hooks);
        self.hooks.extend(
            parsed
                .hooks
                .into_iter()
                .enumerate()
                .filter(|(position, _)| !spent.contains(position))
                .map(|(position, mut hook)| {
                    hook.environment.extend_from_slice(environment);
                    hook.provenance = origin.provenance();
                    SourcedHook {
                        hook,
                        origin: origin.clone(),
                        position,
                    }
                }),
        );
        parsed
            .problems
            .into_iter()
            .map(|problem| HookProblem {
                origin: origin.clone(),
                problem,
            })
            .collect()
    }

    /// Os hooks, com a fonte de cada um.
    pub fn sourced(&self) -> &[SourcedHook] {
        &self.hooks
    }

    /// O hook de que o hook na posição `index` é cópia: o primeiro antes dele com o mesmo evento e
    /// a mesma chave, com quem ele roda uma vez quando os dois casam. `None` quando ele é o
    /// primeiro.
    pub fn original(&self, index: usize) -> Option<&SourcedHook> {
        let hook = &self.hooks.get(index)?.hook;
        self.hooks[..index].iter().find(|earlier| {
            earlier.hook.event == hook.event && earlier.hook.identity == hook.identity
        })
    }

    /// Os hooks, sem a fonte.
    pub fn hooks(&self) -> impl Iterator<Item = &Hook> {
        self.hooks.iter().map(|sourced| &sourced.hook)
    }

    /// Se nenhum hook vale.
    pub const fn is_empty(&self) -> bool {
        self.hooks.is_empty()
    }
}
