//! A varredura de uma pasta contra a base da thread (K21): o walk do `grep` segue os `.gitignore`
//! da pasta, mesmo sem git, e pula o `.git`, o `.jj` e a `.trama-wt` dos checkouts isolados ao
//! lado (K10); a varredura pula também o `.trama`, em qualquer nível. Um arquivo com o mesmo tamanho e o mesmo mtime da base não é relido; os outros
//! são lidos e comparados pelo hash. Só um arquivo comum é lido, sem seguir symlink e sem esperar
//! por um FIFO.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;
use std::time::UNIX_EPOCH;

use rustix::fs::{Mode, OFlags};
use sha2::{Digest, Sha256};
use trama_db::{BaseFile, BaseWrite, ExternalEditBase, GitHead};

use super::{CONTENT_LIMIT, git};

/// A pasta que a varredura pula além das que o walk já pula: a da instância.
const SKIPPED: &str = ".trama";

/// Um arquivo como a varredura o achou.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub hash: String,
    pub size: u64,
    pub mtime: Option<i64>,
    /// O conteúdo, quando cabe no [`CONTENT_LIMIT`].
    pub content: Option<Vec<u8>>,
}

impl Found {
    /// A linha da base com o arquivo achado.
    pub fn write(&self, path: &str, seen: bool, written: bool) -> BaseWrite {
        BaseWrite {
            path: path.to_owned(),
            hash: self.hash.clone(),
            size: self.size,
            mtime: self.mtime,
            seen,
            content: if seen { self.content.clone() } else { None },
            written,
        }
    }
}

/// O que mudou na pasta desde a base.
#[derive(Debug, Default)]
pub struct Scanned {
    /// O HEAD do git da pasta agora.
    pub head: Option<GitHead>,
    /// Os arquivos com outro conteúdo: o caminho, o que a base tinha e o que há agora.
    pub edited: Vec<(String, BaseFile, Found)>,
    pub created: Vec<(String, Found)>,
    pub deleted: Vec<(String, BaseFile)>,
    /// Os arquivos com o mesmo conteúdo cujo tamanho ou mtime a base precisa acertar.
    pub settled: Vec<BaseWrite>,
}

impl Scanned {
    /// Se algum arquivo mudou de conteúdo, apareceu ou sumiu.
    pub const fn changed(&self) -> bool {
        !(self.edited.is_empty() && self.created.is_empty() && self.deleted.is_empty())
    }
}

/// Varre a pasta contra a base, sem os repositórios internos de `inner`, que têm a varredura
/// deles; sem base, todo arquivo entra em `created`.
pub fn scan(root: &Path, base: Option<&ExternalEditBase>, inner: &[String]) -> Scanned {
    let empty = BTreeMap::new();
    let files = base.map_or(&empty, |base| &base.files);
    let mut scanned = Scanned {
        head: git::head(root),
        ..Scanned::default()
    };
    let mut visited = Vec::new();
    for (path, file) in walk(root, inner) {
        let Ok(metadata) = fs::symlink_metadata(&file) else {
            continue;
        };
        let size = metadata.len();
        let mtime = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .and_then(|elapsed| i64::try_from(elapsed.as_nanos()).ok());
        let known = files.get(&path);
        visited.push(path.clone());
        if let Some(known) = known
            && known.size == size
            && known.mtime.is_some()
            && known.mtime == mtime
        {
            continue;
        }
        let Ok((hash, content)) = read(&file) else {
            continue;
        };
        let found = Found {
            hash,
            size,
            mtime,
            content,
        };
        match known {
            None => scanned.created.push((path, found)),
            Some(known) if known.hash == found.hash => {
                scanned.settled.push(found.write(&path, known.seen, false));
            }
            Some(known) => scanned.edited.push((path, known.clone(), found)),
        }
    }
    visited.sort();
    scanned.deleted = files
        .iter()
        .filter(|(path, _)| visited.binary_search(path).is_err())
        .map(|(path, file)| (path.clone(), file.clone()))
        .collect();
    scanned
}

/// Os arquivos comuns da pasta, pelo caminho relativo separado por `/`, em ordem, sem os dos
/// repositórios internos de `inner`.
fn walk(root: &Path, inner: &[String]) -> Vec<(String, std::path::PathBuf)> {
    trama_tools::checkout_files(root)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|file| {
            let relative = relative(root, &file)?;
            let skipped = relative.split('/').any(|part| part == SKIPPED)
                || inner.iter().any(|repository| {
                    relative
                        .strip_prefix(repository.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
                });
            (!skipped).then_some((relative, file))
        })
        .collect()
}

/// O caminho relativo à raiz, separado por `/`; `None` fora dela ou fora de UTF-8.
pub fn relative(root: &Path, path: &Path) -> Option<String> {
    let inside = path.strip_prefix(root).ok()?;
    let parts = inside
        .components()
        .map(|part| part.as_os_str().to_str())
        .collect::<Option<Vec<_>>>()?;
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// O hash do arquivo e o conteúdo, quando ele cabe no [`CONTENT_LIMIT`].
fn read(file: &Path) -> io::Result<(String, Option<Vec<u8>>)> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let mut reader = File::from(rustix::fs::open(file, flags, Mode::empty())?);
    if !reader.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let mut bytes = Vec::new();
    let limit = u64::try_from(CONTENT_LIMIT).unwrap_or(u64::MAX) + 1;
    (&mut reader).take(limit).read_to_end(&mut bytes)?;
    if bytes.len() <= CONTENT_LIMIT {
        return Ok((hash(&bytes), Some(bytes)));
    }
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok((hex(&hasher.finalize()), None))
}

/// O sha256 do conteúdo, em hexadecimal.
pub fn hash(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(digest: &[u8]) -> String {
    use std::fmt::Write as _;
    digest.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}
