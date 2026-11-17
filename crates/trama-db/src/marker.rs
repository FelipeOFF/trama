//! O marcador local do checkout: `.trama/checkout.local.json` na raiz do diretório.
//!
//! Ele guarda os ids do workspace e do checkout, para o Trama reconhecer o diretório mesmo
//! depois de ele ser movido. O `.trama/.gitignore` mantém o marcador fora do git; o resto de
//! `.trama/` pode ser versionado.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use trama_core::{CheckoutId, WorkspaceId};

const DIR: &str = ".trama";
const FILE: &str = "checkout.local.json";
const VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Marker {
    pub(crate) workspace: WorkspaceId,
    pub(crate) checkout: CheckoutId,
}

#[derive(Serialize, Deserialize)]
struct MarkerFile {
    version: u32,
    workspace_id: String,
    checkout_id: String,
}

fn path(root: &Path) -> PathBuf {
    root.join(DIR).join(FILE)
}

fn temporary_name() -> String {
    format!("{FILE}.tmp")
}

/// Os caminhos, relativos à raiz do checkout, que só valem nesta máquina e nunca entram na
/// árvore: o marcador e o temporário da gravação dele. O resto de `.trama/` é versionado.
pub(crate) fn local_paths() -> Vec<PathBuf> {
    vec![
        Path::new(DIR).join(FILE),
        Path::new(DIR).join(temporary_name()),
    ]
}

/// O marcador gravado na raiz, ou `None` se ele não existe ou não é válido.
pub(crate) fn read(root: &Path) -> Option<Marker> {
    let text = fs::read_to_string(path(root)).ok()?;
    let file: MarkerFile = serde_json::from_str(&text).ok()?;
    if file.version != VERSION {
        return None;
    }
    Some(Marker {
        workspace: file.workspace_id.parse().ok()?,
        checkout: file.checkout_id.parse().ok()?,
    })
}

/// Grava o marcador e garante que o `.gitignore` de `.trama/` o deixe fora do git.
pub(crate) fn write(root: &Path, marker: Marker) -> io::Result<()> {
    let dir = root.join(DIR);
    fs::create_dir_all(&dir)?;
    let gitignore = dir.join(".gitignore");
    let current = match fs::read_to_string(&gitignore) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    if !current.lines().any(|line| line.trim() == FILE) {
        let separator = if current.is_empty() || current.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        fs::write(&gitignore, format!("{current}{separator}{FILE}\n"))?;
    }
    let file = MarkerFile {
        version: VERSION,
        workspace_id: marker.workspace.to_string(),
        checkout_id: marker.checkout.to_string(),
    };
    let json = serde_json::to_string_pretty(&file).map_err(io::Error::other)?;
    // Grava num arquivo temporário e renomeia, para nunca deixar um marcador pela metade.
    let temporary = dir.join(temporary_name());
    fs::write(&temporary, format!("{json}\n"))?;
    fs::rename(&temporary, path(root))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker() -> Marker {
        Marker {
            workspace: WorkspaceId::new(),
            checkout: CheckoutId::new(),
        }
    }

    #[test]
    fn a_written_marker_is_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let marker = marker();
        write(dir.path(), marker).unwrap();
        assert_eq!(read(dir.path()), Some(marker));
    }

    #[test]
    fn the_marker_is_ignored_by_git_and_other_rules_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join(DIR)).unwrap();
        fs::write(dir.path().join(DIR).join(".gitignore"), "cache/").unwrap();
        write(dir.path(), marker()).unwrap();
        write(dir.path(), marker()).unwrap();
        let gitignore = fs::read_to_string(dir.path().join(DIR).join(".gitignore")).unwrap();
        assert_eq!(gitignore, "cache/\ncheckout.local.json\n");
    }

    #[test]
    fn a_missing_or_broken_marker_reads_as_none() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read(dir.path()), None);
        fs::create_dir(dir.path().join(DIR)).unwrap();
        fs::write(path(dir.path()), "{ not json").unwrap();
        assert_eq!(read(dir.path()), None);
    }
}
