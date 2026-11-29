//! O índice dos caminhos dos arquivos de um checkout e a busca de um `@x` nele.

use std::io;
use std::path::{Component, Path, PathBuf};

use ignore::WalkBuilder;

use crate::score::{Match, rank};

/// Quantos candidatos um `@x` ambíguo lista (J32).
pub const CANDIDATES: usize = 5;

/// Os arquivos de um checkout, pelo caminho relativo à raiz, com `/` entre os componentes e em
/// ordem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathIndex {
    root: PathBuf,
    paths: Vec<String>,
    /// The indexed folders, in order.
    directories: Vec<String>,
}

/// O que um `@x` acha no índice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    /// O caminho exato, ou o único arquivo cujo caminho termina com ele.
    Found(String),
    /// Os arquivos cujo caminho termina com ele, os [`CANDIDATES`] melhores pela ordem do fuzzy.
    Ambiguous(Vec<String>),
    /// Nenhum arquivo é ele nem termina com ele, mesmo que algum seja parecido.
    Missing,
}

impl PathIndex {
    /// Percorre o checkout em `root` e guarda os arquivos que o `.gitignore` não ignora, dentro e
    /// fora de um repositório git, com os arquivos ocultos e sem a pasta `.git`. O ignore global
    /// da pessoa fica de fora, para o mesmo checkout dar o mesmo índice em qualquer máquina, e os
    /// links simbólicos não são seguidos.
    pub fn build(root: &Path) -> io::Result<Self> {
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{} não é uma pasta", root.display()),
            ));
        }
        let walk = WalkBuilder::new(root)
            .hidden(false)
            .ignore(false)
            .parents(false)
            .git_global(false)
            .require_git(false)
            .follow_links(false)
            .filter_entry(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_none_or(|name| name != ".git" && name != ".jj")
            })
            .build();
        let mut paths = Vec::new();
        let mut directories = Vec::new();
        for entry in walk.flatten() {
            let (Some(kind), Some(path)) = (entry.file_type(), relative(root, entry.path())) else {
                continue;
            };
            if kind.is_file() {
                paths.push(path);
            } else if kind.is_dir() {
                directories.push(path);
            }
        }
        paths.sort();
        directories.sort();
        Ok(Self {
            root: root.to_path_buf(),
            paths,
            directories,
        })
    }

    /// Um índice com estes caminhos relativos, como o de um checkout que já foi percorrido.
    pub fn from_paths<'a>(
        root: impl Into<PathBuf>,
        paths: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let mut paths: Vec<String> = paths.into_iter().map(str::to_owned).collect();
        paths.sort();
        paths.dedup();
        let mut directories: Vec<String> = paths
            .iter()
            .flat_map(|path| {
                path.match_indices('/')
                    .map(move |(at, _)| path[..at].to_owned())
            })
            .collect();
        directories.sort();
        directories.dedup();
        Self {
            root: root.into(),
            paths,
            directories,
        }
    }

    /// A raiz do checkout.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Os caminhos relativos dos arquivos, em ordem.
    pub fn paths(&self) -> &[String] {
        &self.paths
    }

    /// Os `limit` caminhos que mais casam com `query`, do melhor para o pior.
    pub fn search(&self, query: &str, limit: usize) -> Vec<Match> {
        let mut found = rank(query, self.paths.iter().map(String::as_str));
        found.truncate(limit);
        found
    }

    /// Whether the relative path is an indexed folder.
    pub fn is_directory(&self, path: &str) -> bool {
        self.directories
            .binary_search_by(|each| each.as_str().cmp(path))
            .is_ok()
    }

    /// The `limit` files and folders that best match `query`, best first, each folder's path
    /// ending with `/`, for the mention picker's "Files & Directories" (#173).
    pub fn search_entries(&self, query: &str, limit: usize) -> Vec<Match> {
        let directories: Vec<String> = self
            .directories
            .iter()
            .map(|directory| format!("{directory}/"))
            .collect();
        let entries = self.paths.iter().chain(&directories).map(String::as_str);
        let mut found = rank(query, entries);
        found.truncate(limit);
        found
    }

    /// O arquivo de um `@x`: o caminho exato, relativo à raiz ou absoluto dentro dela, vence;
    /// senão, o final de caminho, por componentes inteiros, de um arquivo só. Um final de vários
    /// dá os [`CANDIDATES`] melhores pela ordem do fuzzy, e um caminho só parecido não acha nada.
    pub fn lookup(&self, reference: &str) -> Lookup {
        let Some(wanted) = self.normalized(reference) else {
            return Lookup::Missing;
        };
        if self.paths.binary_search(&wanted).is_ok() {
            return Lookup::Found(wanted);
        }
        let tail = format!("/{wanted}");
        let ending: Vec<&str> = self
            .paths
            .iter()
            .filter(|path| path.ends_with(&tail))
            .map(String::as_str)
            .collect();
        match ending.as_slice() {
            [] => Lookup::Missing,
            [only] => Lookup::Found((*only).to_owned()),
            _ => Lookup::Ambiguous(
                rank(&wanted, ending)
                    .into_iter()
                    .take(CANDIDATES)
                    .map(|found| found.path)
                    .collect(),
            ),
        }
    }

    /// O `@x` como caminho relativo à raiz, sem `./` e sem componentes vazios, ou `None` quando
    /// ele sai da raiz.
    fn normalized(&self, reference: &str) -> Option<String> {
        let path = Path::new(reference);
        let path = if path.is_absolute() {
            path.strip_prefix(&self.root).ok()?
        } else {
            path
        };
        let mut parts = Vec::new();
        for component in path.components() {
            match component {
                Component::Normal(part) => parts.push(part.to_str()?),
                Component::CurDir => {}
                _ => return None,
            }
        }
        (!parts.is_empty()).then(|| parts.join("/"))
    }
}

/// O caminho de `path` relativo a `root`, com `/` entre os componentes, ou `None` fora de UTF-8.
fn relative(root: &Path, path: &Path) -> Option<String> {
    let parts: Option<Vec<&str>> = path
        .strip_prefix(root)
        .ok()?
        .components()
        .map(|component| component.as_os_str().to_str())
        .collect();
    let parts = parts?;
    (!parts.is_empty()).then(|| parts.join("/"))
}
