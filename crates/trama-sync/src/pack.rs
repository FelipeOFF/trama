//! O pacote de mudanças: o que uma instância exporta de uma árvore para outra, em bytes, sem rede.
//!
//! O formato, com os inteiros em little-endian:
//! - a assinatura `TRAMAPAK` (8 bytes) e a versão do formato (u16, hoje 1);
//! - o id da árvore (16 bytes), o epoch (u64) e o id da linha do tempo de origem (16 bytes);
//! - os heads da linha do tempo: a quantidade (u32) e 32 bytes por head;
//! - as mudanças: a quantidade (u32) e, por mudança, o tamanho (u64) e os bytes do Automerge;
//! - os blobs: a quantidade (u32) e, por blob, o hash (32 bytes), o tamanho (u64) e os bytes.

use trama_core::{TimelineId, TreeId};

use crate::{Change, ContentHash, Heads};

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
    pub blobs: Vec<(ContentHash, Vec<u8>)>,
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
}

impl Pack {
    /// O pacote em bytes, no formato descrito no módulo.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(self.tree.as_bytes());
        out.extend_from_slice(&self.epoch.to_le_bytes());
        out.extend_from_slice(self.timeline.as_bytes());
        let heads = self.heads.to_bytes();
        put_count(&mut out, heads.len() / 32);
        out.extend_from_slice(&heads);
        put_count(&mut out, self.changes.len());
        for change in &self.changes {
            put_bytes(&mut out, change.bytes());
        }
        put_count(&mut out, self.blobs.len());
        for (hash, bytes) in &self.blobs {
            out.extend_from_slice(hash.as_bytes());
            put_bytes(&mut out, bytes);
        }
        out
    }

    /// Lê um pacote gravado por [`Pack::to_bytes`].
    pub fn from_bytes(bytes: &[u8]) -> Result<Pack, PackError> {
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
        let count = input.count()?;
        let heads = input.take(count.checked_mul(32).ok_or_else(too_long)?)?;
        let heads = Heads::from_bytes(heads).map_err(format_error)?;
        let mut changes = Vec::new();
        for _ in 0..input.count()? {
            let bytes = input.sized()?;
            changes.push(Change::from_bytes(bytes).map_err(format_error)?);
        }
        let mut blobs = Vec::new();
        for _ in 0..input.count()? {
            let hash = ContentHash::from_bytes(input.take(32)?).map_err(format_error)?;
            blobs.push((hash, input.sized()?.to_vec()));
        }
        if !input.0.is_empty() {
            return Err(format_error("sobram bytes depois dos blobs"));
        }
        Ok(Pack {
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

fn put_count(out: &mut Vec<u8>, count: usize) {
    let count = u32::try_from(count).expect("um pacote tem menos de 2^32 itens de cada tipo");
    out.extend_from_slice(&count.to_le_bytes());
}

fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    out.extend_from_slice(bytes);
}

/// Os bytes que faltam ler do pacote.
struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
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
        Ok(bytes.try_into().expect("take devolve N bytes"))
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
