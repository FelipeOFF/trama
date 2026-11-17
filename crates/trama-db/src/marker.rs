//! O marcador local do checkout: `.trama/checkout.local.json` na raiz do diretório.
//!
//! Ele guarda os ids do workspace e do checkout, para o Trama reconhecer o diretório mesmo
//! depois de ele ser movido, e diz se o diretório é a raiz do workspace (marcador de workspace)
//! ou outro checkout dele (marcador de checkout). O `.trama/.gitignore` mantém o marcador fora do
//! git; o resto de `.trama/` pode ser versionado.
//!
//! A versão 1, gravada pelo M1, não tinha o tipo e continua sendo lida.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use trama_core::{CheckoutId, WorkspaceId};

const DIR: &str = ".trama";
const FILE: &str = "checkout.local.json";
const VERSION: u32 = 2;
const M1_VERSION: u32 = 1;

/// Os ids que o marcador guarda.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Marker {
    pub(crate) workspace: WorkspaceId,
    pub(crate) checkout: CheckoutId,
}

/// O que o marcador diz do diretório.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    /// A raiz de um workspace, com os ids do workspace e do checkout da raiz.
    Workspace,
    /// Um checkout do workspace que não é a raiz dele.
    Checkout,
}

/// Um marcador lido do disco.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) marker: Marker,
    /// O tipo; `None` num marcador do M1, que não o gravava.
    pub(crate) kind: Option<Kind>,
}

#[derive(Serialize, Deserialize)]
struct MarkerFile {
    version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kind: Option<Kind>,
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
pub(crate) fn read(root: &Path) -> Option<Found> {
    let text = fs::read_to_string(path(root)).ok()?;
    let file: MarkerFile = serde_json::from_str(&text).ok()?;
    let kind = match file.version {
        M1_VERSION => None,
        VERSION => Some(file.kind?),
        _ => return None,
    };
    Some(Found {
        marker: Marker {
            workspace: file.workspace_id.parse().ok()?,
            checkout: file.checkout_id.parse().ok()?,
        },
        kind,
    })
}

/// Grava o marcador e garante que o `.gitignore` de `.trama/` o deixe fora do git.
pub(crate) fn write(root: &Path, marker: Marker, kind: Kind) -> io::Result<()> {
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
        kind: Some(kind),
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
        write(dir.path(), marker, Kind::Workspace).unwrap();
        assert_eq!(read(dir.path()).map(|found| found.marker), Some(marker));
    }

    #[test]
    fn the_marker_is_ignored_by_git_and_other_rules_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join(DIR)).unwrap();
        fs::write(dir.path().join(DIR).join(".gitignore"), "cache/").unwrap();
        write(dir.path(), marker(), Kind::Workspace).unwrap();
        write(dir.path(), marker(), Kind::Checkout).unwrap();
        let gitignore = fs::read_to_string(dir.path().join(DIR).join(".gitignore")).unwrap();
        assert_eq!(gitignore, "cache/\ncheckout.local.json\n");
    }

    #[test]
    fn the_marker_says_whether_its_folder_is_the_root_of_a_workspace() {
        let dir = tempfile::tempdir().unwrap();
        for kind in [Kind::Workspace, Kind::Checkout] {
            let marker = marker();
            write(dir.path(), marker, kind).unwrap();
            assert_eq!(
                read(dir.path()),
                Some(Found {
                    marker,
                    kind: Some(kind)
                })
            );
        }
    }

    #[test]
    fn a_marker_written_by_m1_is_read_without_a_kind() {
        let dir = tempfile::tempdir().unwrap();
        let marker = marker();
        fs::create_dir(dir.path().join(DIR)).unwrap();
        let m1 = format!(
            r#"{{"version": 1, "workspace_id": "{}", "checkout_id": "{}"}}"#,
            marker.workspace, marker.checkout
        );
        fs::write(path(dir.path()), m1).unwrap();
        assert_eq!(read(dir.path()), Some(Found { marker, kind: None }));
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
