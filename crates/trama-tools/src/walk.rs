//! Percorre só descritores do checkout. Até os arquivos de ignore passam pela leitura segura.

use std::path::Path;

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use ignore::overrides::{Override, OverrideBuilder};
use rustix::fs::FileType;

use super::path::Resolved;

pub struct Walk<'a> {
    target: &'a Resolved,
    overrides: Override,
}

impl<'a> Walk<'a> {
    pub fn new(target: &'a Resolved, globs: &[String]) -> Result<Self, String> {
        let mut builder = OverrideBuilder::new(&target.root);
        for glob in globs {
            builder
                .add(glob)
                .map_err(|error| format!("`{glob}` is not a valid glob: {error}"))?;
        }
        let overrides = builder
            .build()
            .map_err(|error| format!("The globs cannot be used: {error}"))?;
        Ok(Self { target, overrides })
    }

    /// Visita os arquivos em ordem. O visitante devolve false quando já tem resultados suficientes.
    pub fn files(&self, mut visit: impl FnMut(&Path) -> bool) {
        self.directory(&self.target.root, &[], &mut visit);
    }

    fn directory(
        &self,
        path: &Path,
        parents: &[Gitignore],
        visit: &mut impl FnMut(&Path) -> bool,
    ) -> bool {
        let Ok(entries) = self.target.entries(path) else {
            return true;
        };
        let mut rules = parents.to_vec();
        rules.push(self.ignore(path));
        for entry in entries {
            let is_dir = entry.kind == FileType::Directory;
            if !self.on_the_way(&entry.path) || self.ignored(&entry.path, is_dir, &rules) {
                continue;
            }
            let keep_going = match entry.kind {
                FileType::Directory => self.directory(&entry.path, &rules, visit),
                FileType::RegularFile => visit(&entry.path),
                _ => true,
            };
            if !keep_going {
                return false;
            }
        }
        true
    }

    /// Se o walk desce em `path`: fora do `.git` e do `.jj`, no caminho até o alvo ou dentro dele.
    /// A pasta oculta dos checkouts isolados de um workspace (K10) só entra no caminho até um alvo
    /// que fica dentro dela.
    fn on_the_way(&self, path: &Path) -> bool {
        let name = path.file_name();
        let vcs = name.is_some_and(|name| name == ".git" || name == ".jj");
        let managed = name.is_some_and(|name| name == trama_core::ISOLATED_BESIDE_DIR);
        !vcs && (self.target.real.starts_with(path)
            || (!managed && path.starts_with(&self.target.real)))
    }

    fn ignored(&self, path: &Path, is_dir: bool, rules: &[Gitignore]) -> bool {
        let matched = self.overrides.matched(path, is_dir);
        if !matched.is_none() {
            return matched.is_ignore();
        }
        rules
            .iter()
            .rev()
            .map(|rules| rules.matched(path, is_dir))
            .find(|matched| !matched.is_none())
            .is_some_and(|matched| matched.is_ignore())
    }

    fn ignore(&self, directory: &Path) -> Gitignore {
        let path = directory.join(".gitignore");
        let Ok(real) = path.canonicalize() else {
            return Gitignore::empty();
        };
        let Ok(bytes) = self.target.read(&real) else {
            return Gitignore::empty();
        };
        let mut builder = GitignoreBuilder::new(directory);
        for line in String::from_utf8_lossy(&bytes)
            .trim_start_matches('\u{feff}')
            .lines()
        {
            // Uma regra inválida não descarta as outras regras válidas do arquivo.
            let _ = builder.add_line(Some(path.clone()), line);
        }
        builder.build().unwrap_or_else(|_| Gitignore::empty())
    }
}

#[cfg(test)]
#[path = "walk_tests.rs"]
mod tests;
