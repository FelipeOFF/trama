//! Onde ficam, a partir do HOME da pessoa, os arquivos que o Trama lê do Claude Code e das pastas
//! pessoais de skills.

use std::path::{Path, PathBuf};

/// As pastas pessoais que o Trama lê, a partir de um HOME explícito. O runtime passa o HOME da
/// pessoa, e os testes passam um temporário, para nunca lerem os arquivos reais.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Homes {
    home: PathBuf,
}

impl Homes {
    /// As pastas a partir de `home`.
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Self { home: home.into() }
    }

    /// O HOME de onde as outras pastas saem.
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// `~/.claude`, com as settings, as skills e os plugins do Claude Code.
    pub fn claude_dir(&self) -> PathBuf {
        self.home.join(".claude")
    }

    /// `~/.claude/settings.json`, de onde o Trama lê os hooks de usuário do Claude Code (I05).
    pub fn claude_settings(&self) -> PathBuf {
        self.claude_dir().join("settings.json")
    }

    /// `~/.claude.json`, de onde o Trama só lê o `mcpServers` (I27).
    pub fn claude_json(&self) -> PathBuf {
        self.home.join(".claude.json")
    }

    /// `~/.claude/plugins`, com o `installed_plugins.json` e o `cache/` dos plugins (I15).
    pub fn claude_plugins(&self) -> PathBuf {
        self.claude_dir().join("plugins")
    }

    /// `~/.claude/skills`, uma das pastas pessoais de skills do padrão (I22).
    pub fn claude_skills(&self) -> PathBuf {
        self.claude_dir().join("skills")
    }

    /// `~/.agents/skills`, a pasta pessoal de skills da referência (I22).
    pub fn agents_skills(&self) -> PathBuf {
        self.home.join(".agents").join("skills")
    }

    /// O caminho de uma setting com `~` ou `~/` no começo trocados pelo HOME. Outro caminho,
    /// inclusive `~outra-pessoa`, volta como está.
    pub fn expand(&self, path: &str) -> PathBuf {
        match path.strip_prefix('~') {
            Some("") => self.home.clone(),
            Some(rest) => match rest.strip_prefix('/') {
                Some(inside) => self.home.join(inside),
                None => PathBuf::from(path),
            },
            None => PathBuf::from(path),
        }
    }
}

#[cfg(test)]
#[path = "homes_tests.rs"]
mod tests;
