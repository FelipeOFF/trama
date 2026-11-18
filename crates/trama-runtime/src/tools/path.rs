//! Os caminhos que as tools recebem: relativos à raiz do checkout, ou absolutos dentro dela, e
//! nunca fora dele, nem por `..` nem por symlink (H13).

use std::io;
use std::path::{Component, Path, PathBuf};

/// Um caminho de tool resolvido dentro do checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// O caminho real, com os symlinks resolvidos.
    pub real: PathBuf,
    /// A raiz real do checkout.
    pub root: PathBuf,
}

impl Resolved {
    /// O caminho como o modelo o escreve: relativo à raiz, com `.` para a própria raiz.
    pub fn shown(&self, path: &Path) -> String {
        match path.strip_prefix(&self.root) {
            Ok(relative) if relative.as_os_str().is_empty() => ".".to_owned(),
            Ok(relative) => relative.display().to_string(),
            Err(_) => path.display().to_string(),
        }
    }
}

/// Resolve `path` contra a raiz `root` do checkout. O caminho precisa existir e ficar dentro do
/// checkout depois de resolvidos os symlinks.
pub fn resolve(root: &Path, path: &str) -> Result<Resolved, String> {
    let root = root
        .canonicalize()
        .map_err(|error| format!("The checkout root cannot be read: {error}"))?;
    let lexical = normalized(&root.join(path));
    if !lexical.starts_with(&root) {
        return Err(format!(
            "`{path}` is outside the checkout; tools only reach files inside it."
        ));
    }
    let real = lexical.canonicalize().map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => format!("`{path}` does not exist."),
        _ => format!("`{path}` cannot be read: {error}"),
    })?;
    if !real.starts_with(&root) {
        return Err(format!(
            "`{path}` goes through a symlink that leaves the checkout; tools only reach files \
             inside it."
        ));
    }
    Ok(Resolved { real, root })
}

/// O caminho com `.` e `..` resolvidos sem consultar o disco.
fn normalized(path: &Path) -> PathBuf {
    let mut normal = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normal.pop();
            }
            other => normal.push(other),
        }
    }
    normal
}
