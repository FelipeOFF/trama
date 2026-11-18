//! O pacote de mudanças: o que uma instância exporta de uma árvore para outra, em bytes, sem rede.
//!
//! O formato, com os inteiros em little-endian:
//! - a assinatura `TRAMAPAK` (8 bytes) e a versão do formato (u16, hoje 1);
//! - o id da árvore (16 bytes), o epoch (u64) e o id da linha do tempo de origem (16 bytes);
//! - os heads da linha do tempo: a quantidade (u32) e 32 bytes por head;
//! - as mudanças: a quantidade (u32) e, por mudança, o tamanho (u64) e os bytes do Automerge;
//! - os blobs: a quantidade (u32) e, por blob, o hash (32 bytes), o tamanho (u64) e os bytes.

use std::path::{Component, Path, PathBuf};

use trama_core::{TimelineId, TreeId};

use crate::{Blob, Change, ContentHash, Heads, paths};

const MAGIC: &[u8; 8] = b"TRAMAPAK";
const VERSION: u16 = 1;

/// As mudanças de uma linha do tempo que uma instância manda para outra.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pack {
    /// A árvore das mudanças, com o mesmo id em toda instância.
    pub tree: TreeId,
    /// O epoch da árvore na instância que exportou; as mudanças partem dele.
    pub epoch: u64,
    /// A linha do tempo de origem, que a instância que importa espelha.
    pub timeline: TimelineId,
    /// Os heads da linha do tempo de origem.
    pub heads: Heads,
    /// As mudanças pedidas, as dependências antes de quem depende delas.
    pub changes: Vec<Change>,
    /// Os blobs que as mudanças citam, pelo hash.
    pub blobs: Vec<Blob>,
}

/// Por que um pacote de mudanças foi recusado.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PackError {
    /// Os bytes não são um pacote no formato que esta versão do Trama lê.
    #[error("os bytes não são um pacote de mudanças: {0}")]
    Format(String),
    /// As mudanças dependem de mudanças que nem o pacote nem a árvore têm.
    #[error("faltam {count} mudanças de que o pacote depende")]
    MissingChanges {
        /// Quantas mudanças faltam.
        count: usize,
    },
    /// As mudanças não formam um documento válido da árvore.
    #[error("as mudanças do pacote são inválidas: {0}")]
    Document(String),
    /// Uma mudança grava num arquivo um caminho que não pode ser escrito no checkout.
    #[error("o caminho {path:?} {problem}")]
    Path {
        /// O caminho, como a mudança o grava.
        path: String,
        problem: UnsafePath,
    },
    /// O conteúdo de um blob do pacote não confere com o hash dele.
    #[error("o conteúdo do blob {hash} não confere com o hash")]
    BlobHash { hash: ContentHash },
    /// Uma mudança cita um blob que nem o pacote nem a árvore têm.
    #[error("falta o blob {hash}, que uma mudança do pacote cita")]
    MissingBlob { hash: ContentHash },
    /// A linha do tempo de origem do pacote é, na instância que importa, de outra árvore.
    #[error("a linha do tempo {timeline} é de outra árvore nesta instância")]
    TimelineOfOtherTree { timeline: TimelineId },
}

/// Por que um caminho não pode ser escrito no checkout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum UnsafePath {
    /// O caminho é absoluto.
    #[error("é absoluto")]
    Absolute,
    /// Uma parte do caminho é `..`, que sobe de pasta.
    #[error("sobe de pasta com `..`")]
    Parent,
    /// Uma parte do caminho é `.git`, em qualquer nível.
    #[error("passa por uma pasta `.git`")]
    Git,
    /// O caminho é o do marcador do checkout, que só vale nesta máquina.
    #[error("é o do marcador do checkout")]
    Marker,
    /// Uma parte do caminho é vazia, `.` ou não é um nome de arquivo.
    #[error("tem uma parte vazia, `.` ou inválida")]
    Malformed,
}

/// Se o caminho, separado por `/`, pode ser escrito no checkout: relativo, sem `..`, sem `.git` em
/// nenhum nível e fora dos caminhos de `excluded`, relativos à raiz, como o marcador, sem
/// diferenciar maiúsculas.
pub fn check_path(path: &str, excluded: &[PathBuf]) -> Result<(), UnsafePath> {
    let native = Path::new(path);
    if path.starts_with('/') || native.has_root() || native.is_absolute() {
        return Err(UnsafePath::Absolute);
    }
    let parts: Vec<&str> = path.split('/').collect();
    for part in &parts {
        match *part {
            ".." => return Err(UnsafePath::Parent),
            "" | "." => return Err(UnsafePath::Malformed),
            part if paths::is_git(part) => return Err(UnsafePath::Git),
            part if part.contains('\0') => return Err(UnsafePath::Malformed),
            _ => {}
        }
    }
    // No Windows, `\` e `C:` também separam ou começam um caminho.
    if !native
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(UnsafePath::Malformed);
    }
    if paths::excluded_by(path, excluded).is_some() {
        return Err(UnsafePath::Marker);
    }
    Ok(())
}

impl Pack {
    /// O pacote em bytes, no formato descrito no módulo.
    pub fn to_bytes(&self) -> Result<Vec<u8>, PackError> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(self.tree.as_bytes());
        out.extend_from_slice(&self.epoch.to_le_bytes());
        out.extend_from_slice(self.timeline.as_bytes());
        let heads = self.heads.to_bytes();
        put_count(&mut out, heads.len() / 32)?;
        out.extend_from_slice(&heads);
        put_count(&mut out, self.changes.len())?;
        for change in &self.changes {
            put_bytes(&mut out, change.bytes());
        }
        put_count(&mut out, self.blobs.len())?;
        for blob in &self.blobs {
            out.extend_from_slice(blob.hash.as_bytes());
            put_bytes(&mut out, &blob.bytes);
        }
        Ok(out)
    }

    /// Lê um pacote gravado por [`Pack::to_bytes`].
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, PackError> {
        let mut input = Input(bytes);
        if input.take(MAGIC.len())? != MAGIC {
            return Err(format_error("a assinatura não é a de um pacote"));
        }
        let version = u16::from_le_bytes(input.array()?);
        if version != VERSION {
            return Err(format_error(format!("versão {version} desconhecida")));
        }
        let tree = TreeId::from_bytes(input.take(16)?).map_err(format_error)?;
        let epoch = u64::from_le_bytes(input.array()?);
        let timeline = TimelineId::from_bytes(input.take(16)?).map_err(format_error)?;
        let heads = input.heads()?;
        let changes = input.changes()?;
        let blobs = input.blobs()?;
        if !input.0.is_empty() {
            return Err(format_error("sobram bytes depois dos blobs"));
        }
        Ok(Self {
            tree,
            epoch,
            timeline,
            heads,
            changes,
            blobs,
        })
    }
}

fn format_error(reason: impl ToString) -> PackError {
    PackError::Format(reason.to_string())
}

fn too_long() -> PackError {
    format_error("um tamanho passa do fim do pacote")
}

fn put_count(out: &mut Vec<u8>, count: usize) -> Result<(), PackError> {
    let count = u32::try_from(count).map_err(|_| too_long())?;
    out.extend_from_slice(&count.to_le_bytes());
    Ok(())
}

fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    out.extend_from_slice(bytes);
}

/// Os bytes que faltam ler do pacote.
struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn heads(&mut self) -> Result<Heads, PackError> {
        let count = self.count()?;
        let heads = self.take(count.checked_mul(32).ok_or_else(too_long)?)?;
        let heads = Heads::from_bytes(heads).map_err(format_error)?;
        Ok(heads)
    }
    fn changes(&mut self) -> Result<Vec<Change>, PackError> {
        let mut changes = Vec::new();
        for _ in 0..self.count()? {
            let bytes = self.sized()?;
            changes.push(Change::from_bytes(bytes).map_err(format_error)?);
        }
        Ok(changes)
    }
    fn blobs(&mut self) -> Result<Vec<Blob>, PackError> {
        let mut blobs = Vec::new();
        for _ in 0..self.count()? {
            let hash = ContentHash::from_bytes(self.take(32)?).map_err(format_error)?;
            let bytes = self.sized()?.to_vec();
            blobs.push(Blob { hash, bytes });
        }
        Ok(blobs)
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], PackError> {
        if len > self.0.len() {
            return Err(too_long());
        }
        let (taken, rest) = self.0.split_at(len);
        self.0 = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], PackError> {
        let bytes = self.take(N)?;
        bytes.try_into().map_err(|_| too_long())
    }

    fn count(&mut self) -> Result<usize, PackError> {
        usize::try_from(u32::from_le_bytes(self.array()?)).map_err(|_| too_long())
    }

    /// Um item com o tamanho (u64) antes dos bytes.
    fn sized(&mut self) -> Result<&'a [u8], PackError> {
        let len = usize::try_from(u64::from_le_bytes(self.array()?)).map_err(|_| too_long())?;
        self.take(len)
    }
}
