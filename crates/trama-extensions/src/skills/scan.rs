//! A busca das pastas de skill dentro de uma pasta de skills, como na referência: a busca desce
//! pelas pastas até achar uma com `SKILL.md`, que é uma skill, e não desce além dela.
//!
//! A busca segue symlinks, e cada pasta real é visitada uma vez em todas as buscas de um catálogo:
//! a mesma skill achada por dois caminhos conta uma vez, pelo primeiro (I22 do grill do M4b). Numa
//! pasta do projeto, só entram as pastas e os arquivos cujo caminho real fica dentro da raiz onde
//! a busca começou (H34 do grill do M4): um symlink para fora do checkout não é seguido.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::{SKILL_FILE, SkillProblem};

/// Quantas pastas a busca visita dentro de uma pasta de skills antes de parar.
pub const MAX_DIRECTORIES: usize = 1000;

/// As buscas de um catálogo, com as pastas reais já visitadas.
#[derive(Debug, Default)]
pub struct Scan {
    visited: HashSet<PathBuf>,
    pub problems: Vec<SkillProblem>,
}

impl Scan {
    /// Os `SKILL.md` dentro de `root`, pelo caminho em que foram achados, na ordem dos caminhos.
    /// Uma pasta que não existe não tem nenhum. Com `boundary`, uma pasta ou um `SKILL.md` cujo
    /// caminho real sai dele não entra: o limite de uma pasta do projeto (H34).
    pub fn files(&mut self, root: &Path, boundary: Option<&Path>) -> Vec<PathBuf> {
        let boundary = boundary.map(real);
        let mut found = Vec::new();
        let mut pending = vec![root.to_path_buf()];
        let mut visits = 0;
        while let Some(dir) = pending.pop() {
            let Ok(canonical) = fs::canonicalize(&dir) else {
                continue;
            };
            if boundary
                .as_ref()
                .is_some_and(|boundary| !canonical.starts_with(boundary))
            {
                continue;
            }
            if !self.visited.insert(canonical) {
                continue;
            }
            visits += 1;
            if visits > MAX_DIRECTORIES {
                self.problems.push(SkillProblem::new(
                    root,
                    format!("a busca parou depois de {MAX_DIRECTORIES} pastas, e as skills das outras ficaram de fora"),
                ));
                break;
            }
            let file = dir.join(SKILL_FILE);
            if file.is_file() {
                if boundary
                    .as_ref()
                    .is_none_or(|boundary| real(&file).starts_with(boundary))
                {
                    found.push(file);
                }
                continue;
            }
            let mut children = self.children(&dir);
            children.sort_unstable();
            pending.extend(children.into_iter().rev());
        }
        found
    }

    /// As pastas dentro de `dir`, inclusive pelos symlinks.
    fn children(&mut self, dir: &Path) -> Vec<PathBuf> {
        match fs::read_dir(dir) {
            Ok(entries) => entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.is_dir())
                .collect(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => {
                self.problems.push(SkillProblem::new(
                    dir,
                    format!("não foi possível ler a pasta: {error}"),
                ));
                Vec::new()
            }
        }
    }
}

/// O caminho real, com os symlinks resolvidos; o próprio caminho quando ele não pode ser lido.
fn real(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}
