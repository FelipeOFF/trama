//! A busca, no disco, dos repositórios internos de um workspace, só com a biblioteca padrão.

use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::git;

/// As pastas dentro de `root` que são repositórios internos do workspace, pelo caminho, com os
/// worktrees git ligados depois das pastas que têm o `.git` em pasta.
///
/// A busca desce pela raiz, tenha ela `.git` ou não, e para em cada pasta com `.git` direto nela:
/// o que fica dentro de um repositório interno é dele. Pula as pastas ocultas, não segue links
/// simbólicos e ignora as pastas que não consegue ler. Os submódulos do repositório da raiz
/// nunca contam. Ela não segue o `.gitignore`: numa raiz com git, desce também por pastas grandes
/// e ignoradas, como `node_modules` ou `target`.
pub(crate) fn inner_repositories(root: &Path) -> Vec<PathBuf> {
    let submodules = Submodules::of(root);
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for folder in subfolders(&dir) {
            if git::common_dir(&folder).is_none() {
                pending.push(folder);
            } else if !submodules.contains(&folder) {
                found.push(folder);
            }
        }
    }
    // O repositório fica na pasta do `.git` em pasta, não num worktree dele que venha antes.
    found.sort_by_cached_key(|folder| (folder.join(".git").is_file(), folder.clone()));
    found
}

/// Se a busca a partir de `root` encontra `folder`, sem percorrer o resto do workspace: `folder`
/// tem `.git` direto nela, fica dentro de `root` sem pasta oculta, link simbólico nem outra pasta
/// com `.git` no caminho e não é submódulo do repositório da raiz.
pub(crate) fn finds(root: &Path, folder: &Path) -> bool {
    let Ok(relative) = folder.strip_prefix(root) else {
        return false;
    };
    let mut components = relative.components().peekable();
    if components.peek().is_none() {
        return false;
    }
    let mut current = root.to_path_buf();
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return false;
        };
        current.push(name);
        let last = components.peek().is_none();
        let followed =
            !hidden(name) && fs::symlink_metadata(&current).is_ok_and(|metadata| metadata.is_dir());
        if !followed || git::common_dir(&current).is_some() != last {
            return false;
        }
    }
    !Submodules::of(root).contains(folder)
}

fn hidden(name: &OsStr) -> bool {
    name.as_encoded_bytes().starts_with(b".")
}

/// As subpastas de `dir` que não são ocultas nem links simbólicos.
fn subfolders(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| !hidden(&entry.file_name()))
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .collect()
}

/// Os submódulos do repositório da raiz: as pastas declaradas no `.gitmodules` dela e as que têm
/// o git dir dentro de `modules/` do git dela.
struct Submodules {
    declared: Vec<PathBuf>,
    modules: Vec<PathBuf>,
}

impl Submodules {
    fn of(root: &Path) -> Submodules {
        let Some(git_dir) = git::git_dir(root) else {
            return Submodules {
                declared: Vec::new(),
                modules: Vec::new(),
            };
        };
        let mut modules = vec![git_dir.join("modules")];
        modules.extend(git::common_dir(root).map(|common| common.join("modules")));
        let declared = fs::read_to_string(root.join(".gitmodules"))
            .map(|text| declared_paths(&text))
            .unwrap_or_default()
            .into_iter()
            .map(|path| root.join(path))
            .collect();
        Submodules { declared, modules }
    }

    fn contains(&self, folder: &Path) -> bool {
        self.declared.iter().any(|path| path == folder)
            || git::git_dir(folder)
                .is_some_and(|git_dir| self.modules.iter().any(|dir| git_dir.starts_with(dir)))
    }
}

/// Os caminhos que um `.gitmodules` declara, nas linhas `path = …`.
fn declared_paths(text: &str) -> Vec<PathBuf> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(key, _)| key.trim() == "path")
        .map(|(_, value)| PathBuf::from(value.trim().trim_matches('"')))
        .collect()
}
