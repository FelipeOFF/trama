//! Substitui um arquivo só depois de escrever todo o conteúdo. A temporária é aberta pelo
//! descritor da pasta, para uma troca de symlink não redirecionar a escrita.

use std::ffi::{OsStr, OsString};
use std::fs::{File, Permissions};
use std::io::{self, Read as _, Write};
use std::sync::atomic::{AtomicU64, Ordering};

use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Mode, OFlags, RenameFlags};

use crate::path::revision;

static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

pub fn write(directory: OwnedFd, name: &OsStr, bytes: &[u8], new: bool) -> io::Result<()> {
    replace(directory, name, new, None, |file| file.write_all(bytes)).map(|_| ())
}

pub fn write_if_unchanged(
    directory: OwnedFd,
    name: &OsStr,
    expected: &[u8],
    bytes: &[u8],
) -> io::Result<bool> {
    replace(directory, name, false, Some(expected), |file| {
        file.write_all(bytes)
    })
}

fn replace(
    directory: OwnedFd,
    name: &OsStr,
    new: bool,
    expected: Option<&[u8]>,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<bool> {
    let original = if new {
        None
    } else {
        Some(writable(&directory, name)?)
    };
    let mode = if original.is_some() { 0o600 } else { 0o666 };
    let mut temporary = Temporary::create(directory, Mode::from_raw_mode(mode))?;
    write(&mut temporary.file)?;
    if let Some((permissions, original_revision)) = original {
        temporary.file.set_permissions(permissions)?;
        if let Some(expected) = expected
            && (!matches_expected(&temporary.directory, name, expected)?
                || revision(&fs::statat(
                    &temporary.directory,
                    name,
                    AtFlags::SYMLINK_NOFOLLOW,
                )?) != original_revision)
        {
            return Ok(false);
        }
    }
    temporary.commit(name, new)?;
    Ok(true)
}

fn matches_expected(directory: &OwnedFd, name: &OsStr, expected: &[u8]) -> io::Result<bool> {
    let file = File::from(fs::openat(
        directory,
        name,
        OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )?);
    if !file.metadata()?.is_file() {
        return Ok(false);
    }
    let mut current = Vec::new();
    file.take((expected.len() as u64).saturating_add(1))
        .read_to_end(&mut current)?;
    Ok(current == expected)
}
fn writable(directory: &OwnedFd, name: &OsStr) -> io::Result<(Permissions, u64)> {
    let file = File::from(fs::openat(
        directory,
        name,
        OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )?);
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "only regular files can be written",
        ));
    }
    Ok((metadata.permissions(), revision(&fs::fstat(&file)?)))
}

struct Temporary {
    directory: OwnedFd,
    name: OsString,
    file: File,
    installed: bool,
}

impl Temporary {
    fn create(directory: OwnedFd, mode: Mode) -> io::Result<Self> {
        let name = OsString::from(format!(
            ".trama-edit-{}-{}",
            std::process::id(),
            NEXT_FILE.fetch_add(1, Ordering::Relaxed),
        ));
        let file = File::from(fs::openat(
            &directory,
            &name,
            OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::CREATE | OFlags::EXCL,
            mode,
        )?);
        Ok(Self {
            directory,
            name,
            file,
            installed: false,
        })
    }

    fn commit(&mut self, name: &OsStr, new: bool) -> io::Result<()> {
        let flags = if new {
            RenameFlags::NOREPLACE
        } else {
            RenameFlags::empty()
        };
        fs::renameat_with(&self.directory, &self.name, &self.directory, name, flags)?;
        self.installed = true;
        Ok(())
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        if !self.installed {
            let _ = fs::unlinkat(&self.directory, &self.name, AtFlags::empty());
        }
    }
}

#[cfg(test)]
#[path = "write_file_tests.rs"]
mod tests;
