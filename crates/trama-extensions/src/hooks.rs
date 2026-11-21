//! As fontes dos hooks (I05, I13 do grill do M4b).
//!
//! O bloco `hooks` de cada arquivo de settings do Trama, da instância e do workspace, dos
//! arquivos de settings do Claude Code ([`crate::claude_code`]) e do frontmatter de cada skill
//! invocada na thread. Os hooks das fontes se somam: uma
//! fonte acrescenta hooks aos das outras, em vez de substituí-los, como no Claude Code.

use std::fmt;
use std::path::PathBuf;

use serde_json::Value;
use trama_hooks::Hook;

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
    /// O frontmatter de uma skill invocada na thread: o `SKILL.md` e a invocação que registrou
    /// os hooks dele.
    Skill { file: PathBuf, invocation: i64 },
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
            | Self::Skill { file, .. } => file,
        }
    }

    /// O nome estável da fonte: `instance`, `workspace`, `claude_user`, `claude_project`,
    /// `claude_local` ou `skill`.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Instance(_) => "instance",
            Self::Workspace(_) => "workspace",
            Self::ClaudeUser(_) => "claude_user",
            Self::ClaudeProject(_) => "claude_project",
            Self::ClaudeLocal(_) => "claude_local",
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

/// Os hooks que valem: os de todas as fontes, na ordem em que foram somados.
#[derive(Debug, Clone, Default)]
pub struct HookCatalog {
    hooks: Vec<SourcedHook>,
}

impl HookCatalog {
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
        let parsed = trama_hooks::parse(hooks);
        self.hooks.extend(
            parsed
                .hooks
                .into_iter()
                .enumerate()
                .filter(|(position, _)| !spent.contains(position))
                .map(|(position, hook)| SourcedHook {
                    hook,
                    origin: origin.clone(),
                    position,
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
