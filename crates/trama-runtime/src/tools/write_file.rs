//! Substitui um arquivo só depois de escrever todo o conteúdo. A temporária é aberta pelo
//! descritor da pasta, para uma troca de symlink não redirecionar a escrita.

use std::ffi::{OsStr, OsString};
use std::fs::{File, Permissions};
use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};

use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Mode, OFlags, RenameFlags};

static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

pub fn write(directory: OwnedFd, name: &OsStr, bytes: &[u8], new: bool) -> io::Result<()> {
    replace(directory, name, new, |file| file.write_all(bytes))
}

fn replace(
    directory: OwnedFd,
    name: &OsStr,
    new: bool,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let permissions = if new {
        None
    } else {
        Some(writable(&directory, name)?)
    };
    let mode = if permissions.is_some() { 0o600 } else { 0o666 };
    let mut temporary = Temporary::create(directory, Mode::from_raw_mode(mode))?;
    write(&mut temporary.file)?;
    if let Some(permissions) = permissions {
        temporary.file.set_permissions(permissions)?;
    }
    temporary.commit(name, new)
}

fn writable(directory: &OwnedFd, name: &OsStr) -> io::Result<Permissions> {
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
    Ok(metadata.permissions())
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
