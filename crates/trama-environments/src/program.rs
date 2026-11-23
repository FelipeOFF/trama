//! O executável de um programa no `PATH` que o chamador dá.

use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// O primeiro `program` executável nas pastas de `path`; um nome com `/` vale como está, e sem
/// `path`, ou sem achá-lo, o nome vai para o `PATH` do processo.
pub fn resolve(program: &str, path: Option<&OsStr>) -> PathBuf {
    if program.contains('/') {
        return PathBuf::from(program);
    }
    path.and_then(|path| {
        std::env::split_paths(path)
            .map(|dir| dir.join(program))
            .find(|candidate| executable(candidate))
    })
    .unwrap_or_else(|| PathBuf::from(program))
}

fn executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}
