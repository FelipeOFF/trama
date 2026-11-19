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
    let permissions = if new {
        None
    } else {
        Some(writable(&directory, name)?)
    };
    let mut temporary = Temporary::create(directory)?;
    temporary.file.write_all(bytes)?;
    if let Some(permissions) = permissions {
        temporary.file.set_permissions(permissions)?;
    }
    let flags = if new {
        RenameFlags::NOREPLACE
    } else {
        RenameFlags::empty()
    };
    Ok(fs::renameat_with(
        &temporary.directory,
        &temporary.name,
        &temporary.directory,
        name,
        flags,
    )?)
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
}

impl Temporary {
    fn create(directory: OwnedFd) -> io::Result<Self> {
        let name = OsString::from(format!(
            ".trama-edit-{}-{}",
            std::process::id(),
            NEXT_FILE.fetch_add(1, Ordering::Relaxed),
        ));
        let file = File::from(fs::openat(
            &directory,
            &name,
            OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::CREATE | OFlags::EXCL,
            Mode::from_raw_mode(0o666),
        )?);
        Ok(Self {
            directory,
            name,
            file,
        })
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::unlinkat(&self.directory, &self.name, AtFlags::empty());
    }
}
