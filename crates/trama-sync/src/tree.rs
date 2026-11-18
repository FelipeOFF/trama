//! O modelo da árvore sobre um documento Automerge.
//!
//! A raiz do documento tem o mapa `files`, com um mapa por arquivo, na chave do id do arquivo.
//! Cada arquivo guarda `path`, `kind`, `executable`, o registrador `state` e o conteúdo do tipo:
//! `text` (objeto de texto), `blob` (o hash) ou `target` (o alvo do link).
//!
//! A chave de um arquivo nunca sai do mapa. Apagar grava [`DELETED`] no registrador `state`, e
//! cada edição grava nele um valor novo, maior que os que ela viu. Assim uma edição e uma exclusão
//! concorrentes deixam os dois valores no registrador, e a leitura decide: o arquivo fica vivo se
//! algum valor não é a exclusão. Apagar a chave faria a exclusão vencer sempre.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use automerge::transaction::{CommitOptions, Transactable, Transaction};
use automerge::{
    ActorId, Automerge, ChangeHash, ObjId, ObjType, PatchLog, ROOT, ReadDoc, ScalarValue, Value,
    legacy,
};
use trama_core::{FileId, FileKind, Timestamp, TreeId};
use uuid::Uuid;

use crate::pack::check_path;
use crate::paths::folded;
use crate::{Content, ContentHash, Pack, PackError, SyncError};

const FILES: &str = "files";
const PATH: &str = "path";
const KIND: &str = "kind";
const EXECUTABLE: &str = "executable";
const STATE: &str = "state";
const TEXT: &str = "text";
const BLOB: &str = "blob";
const TARGET: &str = "target";

/// O valor do registrador `state` de um arquivo apagado. Um arquivo vivo tem valor maior.
const DELETED: i64 = 0;

/// A mensagem da mudança que abre um epoch, igual em toda instância.
const EPOCH_MESSAGE: &str = "compact";

/// O actor do epoch: o UUID v5 do número do epoch no espaço do id da árvore (D20). Não é um id do
/// Trama, que só aceita v4.
fn epoch_actor(tree: TreeId, epoch: u64) -> ActorId {
    let namespace = Uuid::from_bytes(*tree.as_bytes());
    let name = format!("epoch:{epoch}");
    ActorId::from(*Uuid::new_v5(&namespace, name.as_bytes()).as_bytes())
}

/// O estado de uma linha do tempo: os heads do histórico da árvore, em ordem.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Heads(Vec<ChangeHash>);

impl Heads {
    fn new(mut hashes: Vec<ChangeHash>) -> Self {
        hashes.sort();
        hashes.dedup();
        Self(hashes)
    }

    /// Os hashes de 32 bytes concatenados, como ficam gravados.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.0.iter().flat_map(|hash| hash.0).collect()
    }

    /// Lê os heads gravados por [`Heads::to_bytes`].
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, SyncError> {
        if !bytes.len().is_multiple_of(32) {
            return Err(SyncError::Document(format!(
                "os heads têm {} bytes, que não é múltiplo de 32",
                bytes.len()
            )));
        }
        let hashes = bytes
            .chunks_exact(32)
            .map(|chunk| {
                ChangeHash::try_from(chunk).map_err(|error| SyncError::Document(error.to_string()))
            })
            .collect::<Result<_, _>>()?;
        Ok(Self::new(hashes))
    }

    /// Os heads das duas linhas do tempo juntos: o estado que vê as mudanças de ambas. Os que são
    /// ancestrais de outro continuam; [`Tree::union`] os tira.
    #[must_use]
    pub fn concat(&self, other: &Self) -> Self {
        Self::new(self.0.iter().chain(&other.0).copied().collect())
    }
}

/// Uma mudança da árvore, nos bytes do Automerge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    hash: [u8; 32],
    bytes: Vec<u8>,
}

/// A mudança do Automerge nos bytes dela.
fn decode(bytes: &[u8]) -> Result<automerge::Change, SyncError> {
    automerge::Change::try_from(bytes).map_err(|error| SyncError::Document(error.to_string()))
}

impl Change {
    /// Lê uma mudança nos bytes do Automerge; o hash sai dos bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, SyncError> {
        Ok(Self::of(&decode(bytes)?))
    }

    fn of(change: &automerge::Change) -> Self {
        Self {
            hash: change.hash().0,
            bytes: change.raw_bytes().to_vec(),
        }
    }

    /// Os hashes dos blobs que a mudança grava num arquivo, sem repetição.
    pub fn blobs(&self) -> Result<Vec<ContentHash>, SyncError> {
        let mut blobs = cited_blobs(&decode(&self.bytes)?);
        blobs.sort();
        blobs.dedup();
        Ok(blobs)
    }

    /// O hash da mudança, que a identifica no histórico.
    pub const fn hash(&self) -> &[u8; 32] {
        &self.hash
    }

    /// Os bytes da mudança, que [`Tree::load`] lê de volta.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// Os hashes que a mudança grava como blob de um arquivo.
fn cited_blobs(change: &automerge::Change) -> Vec<ContentHash> {
    puts(change, BLOB)
        .into_iter()
        .filter_map(|value| match value {
            ScalarValue::Bytes(bytes) => ContentHash::from_bytes(&bytes).ok(),
            _ => None,
        })
        .collect()
}

/// Os valores que a mudança grava, com `put`, nas chaves `key` de qualquer mapa.
fn puts(change: &automerge::Change, key: &str) -> Vec<ScalarValue> {
    change
        .decode()
        .operations
        .into_iter()
        .filter_map(|op| match (op.key, op.action) {
            (legacy::Key::Map(name), legacy::OpType::Put(value)) if name == key => Some(value),
            _ => None,
        })
        .collect()
}

/// O resultado de gravar edições: a mudança nova e os heads depois dela.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    /// Os heads da linha do tempo que recebeu as edições.
    pub heads: Heads,
    /// A mudança, para o banco guardar.
    pub change: Change,
}

/// A mensagem e o instante gravados numa mudança.
#[derive(Debug, Clone, Copy)]
pub struct CommitInfo<'a> {
    pub message: &'a str,
    pub time: Timestamp,
}

impl CommitInfo<'_> {
    fn options(self) -> CommitOptions {
        CommitOptions::default()
            .with_message(self.message)
            .with_time(self.time.as_millis().div_euclid(1000))
    }
}

/// Um arquivo vivo numa linha do tempo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub id: FileId,
    /// O caminho relativo à raiz do checkout, separado por `/`.
    pub path: String,
    pub executable: bool,
    pub content: Content,
}

/// Uma edição de um arquivo da árvore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// Um arquivo novo, com um id que a árvore ainda não tem.
    Create {
        id: FileId,
        path: String,
        executable: bool,
        content: Content,
    },
    /// O arquivo muda de caminho e mantém o id.
    Rename { id: FileId, path: String },
    /// O arquivo passa a ter este conteúdo.
    Write { id: FileId, content: Content },
    /// O bit de execução do arquivo muda.
    SetExecutable { id: FileId, executable: bool },
    /// O arquivo é apagado.
    Delete { id: FileId },
}

impl Edit {
    /// O arquivo que a edição muda.
    pub const fn file(&self) -> FileId {
        match self {
            Self::Create { id, .. }
            | Self::Rename { id, .. }
            | Self::Write { id, .. }
            | Self::SetExecutable { id, .. }
            | Self::Delete { id } => *id,
        }
    }
}

/// A árvore: o histórico de mudanças de um documento Automerge.
#[derive(Debug, Clone)]
pub struct Tree {
    doc: Automerge,
}

impl Tree {
    /// Uma árvore nova, com a primeira mudança: o mapa de arquivos, vazio.
    ///
    /// O `actor` identifica quem edita; cada instância usa o seu.
    pub fn create(actor: [u8; 16], info: CommitInfo<'_>) -> Result<(Self, Commit), SyncError> {
        let mut doc = Automerge::new().with_actor(ActorId::from(actor));
        let mut tx = doc.transaction();
        tx.put_object(ROOT, FILES, ObjType::Map)?;
        let (hash, _) = tx.commit_with(info.options());
        let hash = hash.ok_or_else(|| SyncError::Document("a árvore nasceu vazia".to_owned()))?;
        let tree = Self { doc };
        let commit = tree.commit(hash)?;
        Ok((tree, commit))
    }

    /// A árvore a partir das mudanças gravadas, em qualquer ordem.
    pub fn load<B: AsRef<[u8]>>(changes: &[B], actor: [u8; 16]) -> Result<Self, SyncError> {
        let changes = changes
            .iter()
            .map(|bytes| decode(bytes.as_ref()))
            .collect::<Result<Vec<_>, _>>()?;
        let mut doc = Automerge::new().with_actor(ActorId::from(actor));
        doc.apply_changes(changes)?;
        let missing = doc.get_missing_deps(&[]);
        if !missing.is_empty() {
            return Err(SyncError::Document(format!(
                "faltam {} mudanças de que outras dependem",
                missing.len()
            )));
        }
        Ok(Self { doc })
    }

    /// Os arquivos vivos da linha do tempo, por caminho, um caminho para cada arquivo.
    ///
    /// As regras de conflito do merge saem daqui, da leitura, para darem o mesmo resultado em
    /// qualquer instância e depois de uma compactação:
    /// - a edição vence a exclusão concorrente (o registrador `state`);
    /// - nas renomeações concorrentes e nas edições concorrentes de um binário ou de um link, vence
    ///   o valor que o Automerge escolhe, a op de maior id, igual em toda instância;
    /// - as pastas que só diferem em maiúsculas viram uma, com a grafia, em cada nível, do arquivo
    ///   de menor id que passa por ele;
    /// - dois arquivos no mesmo caminho, sem diferenciar maiúsculas, ficam os dois: o de menor id
    ///   com o caminho, o outro com ` (conflito <8 hex do id>)` antes da extensão, enquanto o
    ///   caminho for disputado.
    pub fn files(&self, at: &Heads) -> Result<Vec<File>, SyncError> {
        let heads = self.known(at)?;
        let files = files_object(self.doc.get_at(ROOT, FILES, heads)?)?;
        let mut found = Vec::new();
        for key in self.doc.keys_at(&files, heads) {
            let id = file_id(&key)?;
            let file = map_object(self.doc.get_at(&files, key.as_str(), heads)?, id)?;
            if let Some(file) = read_file(&self.doc, id, &file, heads)? {
                found.push(file);
            }
        }
        Ok(separate(found))
    }

    /// Grava as edições numa mudança nova, feita a partir dos heads `at`.
    ///
    /// Devolve `None` quando as edições não mudam nada.
    pub fn apply(
        &mut self,
        at: &Heads,
        edits: &[Edit],
        info: CommitInfo<'_>,
    ) -> Result<Option<Commit>, SyncError> {
        if edits.is_empty() {
            return Ok(None);
        }
        let heads = self.known(at)?.to_vec();
        let mut tx = self
            .doc
            .transaction_at(PatchLog::inactive(), &heads)
            .map_err(|error| SyncError::Document(error.to_string()))?;
        let files = files_object(tx.get(ROOT, FILES)?)?;
        write_edits(&mut tx, &files, edits)?;
        let (hash, _) = tx.commit_with(info.options());
        hash.map(|hash| self.commit(hash)).transpose()
    }

    /// O estado que vê as mudanças das duas linhas do tempo: o merge de uma na outra.
    ///
    /// Os heads que já são ancestrais de outro saem, então mesclar de novo o que já entrou devolve
    /// os mesmos heads, e dois estados iguais têm sempre os mesmos heads.
    pub fn union(&self, a: &Heads, b: &Heads) -> Result<Heads, SyncError> {
        let all = a.concat(b);
        let candidates = self.known(&all)?;
        let ancestors = self.reachable(candidates.iter().flat_map(|hash| self.deps(hash)));
        Ok(Heads::new(
            candidates
                .iter()
                .filter(|hash| !ancestors.contains(*hash))
                .copied()
                .collect(),
        ))
    }

    /// Os heads de todas as mudanças que a árvore tem, de todas as linhas do tempo: o que outra
    /// instância informa para receber só o que lhe falta.
    pub fn heads(&self) -> Heads {
        Heads::new(self.doc.get_heads())
    }

    /// As mudanças que levam ao estado `upto` e que não estão no histórico de `have`, as
    /// dependências antes de quem depende delas. Sem `have`, todas as que levam a `upto`.
    ///
    /// Um head de `have` que a árvore não tem é ignorado: é uma mudança do outro lado, e o que
    /// ele tem abaixo dela pode vir de novo, sem prejuízo.
    pub fn changes(&self, upto: &Heads, have: Option<&Heads>) -> Result<Vec<Change>, SyncError> {
        let wanted = self.reachable(self.known(upto)?.iter().copied());
        let have: Vec<ChangeHash> = have
            .map(|have| {
                have.0
                    .iter()
                    .filter(|hash| self.has(hash))
                    .copied()
                    .collect()
            })
            .unwrap_or_default();
        Ok(self
            .doc
            .get_changes(&have)
            .iter()
            .filter(|change| wanted.contains(&change.hash()))
            .map(Change::of)
            .collect())
    }

    /// Aplica as mudanças de um pacote vindo de outra instância; um pacote recusado não muda a
    /// árvore.
    ///
    /// Recusa o pacote inteiro quando:
    /// - uma mudança grava num arquivo um caminho absoluto, com `..`, com `.git` em qualquer nível
    ///   ou dentro dos caminhos de `excluded`, como o marcador, mesmo que outra mudança o troque
    ///   depois;
    /// - o conteúdo de um blob não confere com o hash, ou uma mudança cita um blob que nem o
    ///   pacote nem `stored`, os blobs que a árvore já guarda, têm;
    /// - as mudanças dependem de outras que nem o pacote nem a árvore têm, ou os heads do pacote
    ///   não formam um estado legível.
    pub fn receive(
        &mut self,
        pack: &Pack,
        excluded: &[PathBuf],
        stored: &HashSet<ContentHash>,
    ) -> Result<(), PackError> {
        let changes = pack
            .changes
            .iter()
            .map(|change| automerge::Change::try_from(change.bytes()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| PackError::Document(error.to_string()))?;
        let mut cited = HashSet::new();
        for change in &changes {
            for value in puts(change, PATH) {
                if let ScalarValue::Str(path) = value {
                    check_path(&path, excluded).map_err(|problem| PackError::Path {
                        path: path.to_string(),
                        problem,
                    })?;
                }
            }
            cited.extend(cited_blobs(change));
        }
        let mut carried = HashSet::new();
        for blob in &pack.blobs {
            if ContentHash::of(&blob.bytes) != blob.hash {
                return Err(PackError::BlobHash { hash: blob.hash });
            }
            carried.insert(blob.hash);
        }
        if let Some(hash) = cited
            .into_iter()
            .filter(|hash| !carried.contains(hash) && !stored.contains(hash))
            .min()
        {
            return Err(PackError::MissingBlob { hash });
        }
        let mut doc = self.doc.clone();
        doc.apply_changes(changes)
            .map_err(|error| PackError::Document(error.to_string()))?;
        let missing = doc.get_missing_deps(&pack.heads.0);
        if !missing.is_empty() {
            return Err(PackError::MissingChanges {
                count: missing.len(),
            });
        }
        let received = Self { doc };
        received
            .files(&pack.heads)
            .map_err(|error| PackError::Document(error.to_string()))?;
        *self = received;
        Ok(())
    }

    /// Se a árvore tem a mudança.
    fn has(&self, hash: &ChangeHash) -> bool {
        self.doc.get_change_meta_by_hash(hash).is_some()
    }

    /// As mudanças de `start` e todas de que elas dependem.
    fn reachable(&self, start: impl IntoIterator<Item = ChangeHash>) -> HashSet<ChangeHash> {
        let mut to_visit: Vec<ChangeHash> = start.into_iter().collect();
        let mut found = HashSet::new();
        while let Some(hash) = to_visit.pop() {
            if found.insert(hash) {
                to_visit.extend(self.deps(&hash));
            }
        }
        found
    }

    /// As mudanças de que a mudança depende diretamente.
    fn deps(&self, hash: &ChangeHash) -> Vec<ChangeHash> {
        self.doc
            .get_change_meta_by_hash(hash)
            .map(|meta| meta.deps)
            .unwrap_or_default()
    }

    /// O epoch `epoch` da árvore `tree` com os arquivos vivos da linha do tempo: um documento
    /// novo, numa mudança só, sem o histórico nem os arquivos apagados.
    ///
    /// Os arquivos mantêm o id e o modelo (registrador `state` incluso), para as edições seguintes
    /// seguirem as mesmas regras. O resultado é determinístico: o actor sai do id da árvore e do
    /// número do epoch, o instante é zero e os arquivos entram em ordem de caminho. Duas árvores
    /// com os mesmos arquivos geram os mesmos bytes, seja qual for o histórico de cada uma. Os
    /// arquivos entram como [`Tree::files`] os lê: o que tinha ` (conflito …)` passa a ter esse
    /// caminho de fato.
    pub fn compact(&self, at: &Heads, tree: TreeId, epoch: u64) -> Result<Commit, SyncError> {
        let edits: Vec<Edit> = self
            .files(at)?
            .into_iter()
            .map(|file| Edit::Create {
                id: file.id,
                path: file.path,
                executable: file.executable,
                content: file.content,
            })
            .collect();
        let mut doc = Automerge::new().with_actor(epoch_actor(tree, epoch));
        let mut tx = doc.transaction();
        let files = tx.put_object(ROOT, FILES, ObjType::Map)?;
        write_edits(&mut tx, &files, &edits)?;
        let options = CommitOptions::default()
            .with_message(EPOCH_MESSAGE)
            .with_time(0);
        let (hash, _) = tx.commit_with(options);
        let hash = hash.ok_or_else(|| SyncError::Document("o epoch nasceu vazio".to_owned()))?;
        Self { doc }.commit(hash)
    }

    /// Se as duas linhas do tempo estão no mesmo estado: se viram as mesmas mudanças.
    ///
    /// Os heads gravados podem diferir no mesmo estado, porque [`Heads::concat`] guarda também um
    /// head que é ancestral de outro.
    pub fn same_state(&self, a: &Heads, b: &Heads) -> Result<bool, SyncError> {
        Ok(self.state(a)? == self.state(b)?)
    }

    /// Os heads sem os que são ancestrais de outro head: o estado, que não depende de como os
    /// heads foram juntados.
    fn state(&self, at: &Heads) -> Result<Heads, SyncError> {
        let heads = self.known(at)?;
        if heads.len() < 2 {
            return Ok(at.clone());
        }
        let kept = heads.iter().filter(|head| {
            let others: Vec<ChangeHash> = heads
                .iter()
                .filter(|other| other != head)
                .copied()
                .collect();
            // As mudanças que os outros heads não viram; um ancestral deles fica de fora.
            self.doc
                .get_changes_meta(&others)
                .iter()
                .any(|change| change.hash == **head)
        });
        Ok(Heads::new(kept.copied().collect()))
    }

    /// Os heads, se todos são mudanças que a árvore tem.
    fn known<'a>(&self, at: &'a Heads) -> Result<&'a [ChangeHash], SyncError> {
        match self.doc.get_missing_deps(&at.0).first() {
            Some(unknown) => Err(SyncError::Document(format!(
                "a linha do tempo aponta para a mudança {unknown}, que a árvore não tem"
            ))),
            None => Ok(&at.0),
        }
    }

    fn commit(&self, hash: ChangeHash) -> Result<Commit, SyncError> {
        let change = self.doc.get_change_by_hash(&hash).ok_or_else(|| {
            SyncError::Document(format!("a mudança {hash} sumiu depois do commit"))
        })?;
        Ok(Commit {
            heads: Heads::new(vec![hash]),
            change: Change::of(&change),
        })
    }
}

/// Os arquivos com um caminho para cada um, por caminho.
///
/// As pastas que só diferem em maiúsculas viram uma só: cada nível de pasta fica com a grafia do
/// arquivo de menor id que passa por ele. Depois disso, dois arquivos com ids diferentes no mesmo
/// caminho, sem diferenciar maiúsculas, ficam os dois: o de menor id fica com o caminho, e o outro
/// ganha ` (conflito <8 hex do id>)` antes da extensão. O caminho com sufixo nunca toma o de outro
/// arquivo nem o de uma pasta, também sem diferenciar maiúsculas: se ele já existe, o sufixo ganha
/// um número, a partir de 2. O resultado só depende dos ids e dos caminhos.
fn separate(mut files: Vec<File>) -> Vec<File> {
    join_folders(&mut files);
    files.sort_by_cached_key(|file| (folded(&file.path), file.id));
    let losers: Vec<usize> = (1..files.len())
        .filter(|&i| folded(&files[i].path) == folded(&files[i - 1].path))
        .collect();
    let mut taken: HashSet<String> = HashSet::new();
    for file in &files {
        let path = folded(&file.path);
        let folders = path.match_indices('/').map(|(at, _)| &path[..at]);
        taken.extend(folders.map(str::to_owned));
        taken.insert(path);
    }
    for i in losers {
        let mut attempt = 1;
        let mut path = suffixed(&files[i].path, files[i].id, attempt);
        while taken.contains(&folded(&path)) {
            attempt += 1;
            path = suffixed(&files[i].path, files[i].id, attempt);
        }
        taken.insert(folded(&path));
        files[i].path = path;
    }
    files.sort_by(|a, b| a.path.cmp(&b.path).then(a.id.cmp(&b.id)));
    files
}

/// Grava em cada pasta do caminho de cada arquivo a grafia do arquivo de menor id que passa por
/// ela, para as pastas que só diferem em maiúsculas virarem uma só. O nome do arquivo fica.
fn join_folders(files: &mut [File]) {
    let mut by_id: Vec<&File> = files.iter().collect();
    by_id.sort_by_key(|file| file.id);
    // A grafia de cada nível de pasta, pelo caminho dele sem diferenciar maiúsculas.
    let mut spelling: HashMap<String, String> = HashMap::new();
    for file in by_id {
        for (start, end) in folders(&file.path) {
            spelling
                .entry(folded(&file.path[..end]))
                .or_insert_with(|| file.path[start..end].to_owned());
        }
    }
    for file in files {
        let name = file.path.rfind('/').map_or(0, |slash| slash + 1);
        let mut joined = String::with_capacity(file.path.len());
        for (_, end) in folders(&file.path) {
            joined.push_str(&spelling[&folded(&file.path[..end])]);
            joined.push('/');
        }
        joined.push_str(&file.path[name..]);
        file.path = joined;
    }
}

/// O começo e o fim, em bytes, de cada pasta do caminho, de cima para baixo.
fn folders(path: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut start = 0;
    path.match_indices('/').map(move |(end, _)| {
        let folder = (start, end);
        start = end + 1;
        folder
    })
}

/// O caminho com ` (conflito <8 hex do id>)` antes da extensão do nome; da tentativa 2 em diante,
/// com o número dela depois do hex.
fn suffixed(path: &str, id: FileId, attempt: u64) -> String {
    let name_at = path.rfind('/').map_or(0, |slash| slash + 1);
    let end = path[name_at..]
        .rfind('.')
        .filter(|&dot| dot > 0)
        .map_or(path.len(), |dot| name_at + dot);
    let hex = &id.to_string()[..8];
    let number = if attempt > 1 {
        format!(" {attempt}")
    } else {
        String::new()
    };
    format!("{} (conflito {hex}{number}){}", &path[..end], &path[end..])
}

/// Grava as edições no mapa de arquivos, dentro da transação.
fn write_edits(tx: &mut Transaction<'_>, files: &ObjId, edits: &[Edit]) -> Result<(), SyncError> {
    // O registrador `state` de cada arquivo tocado recebe um valor só, no fim.
    let mut touched: BTreeMap<FileId, (ObjId, bool)> = BTreeMap::new();
    for edit in edits {
        write_edit(tx, files, edit, &mut touched)?;
    }
    for (file, alive) in touched.values() {
        let state = if *alive {
            next_state(tx, file)?
        } else {
            DELETED
        };
        tx.put(file, STATE, state)?;
    }
    Ok(())
}

fn files_object(found: Option<(Value<'_>, ObjId)>) -> Result<ObjId, SyncError> {
    match found {
        Some((Value::Object(ObjType::Map), id)) => Ok(id),
        _ => Err(SyncError::Document(
            "o documento não tem o mapa de arquivos".to_owned(),
        )),
    }
}

fn file_id(key: &str) -> Result<FileId, SyncError> {
    key.parse()
        .map_err(|_| SyncError::Document(format!("{key:?} não é o id de um arquivo")))
}

fn map_object(found: Option<(Value<'_>, ObjId)>, id: FileId) -> Result<ObjId, SyncError> {
    match found {
        Some((Value::Object(ObjType::Map), object)) => Ok(object),
        _ => Err(SyncError::Document(format!("o arquivo {id} não é um mapa"))),
    }
}

fn existing(tx: &Transaction<'_>, files: &ObjId, id: FileId) -> Result<ObjId, SyncError> {
    match tx.get(files, id.to_string())? {
        Some((Value::Object(ObjType::Map), object)) => Ok(object),
        _ => Err(SyncError::UnknownFile(id)),
    }
}

/// Um valor do registrador `state` maior que todos os que a edição vê.
fn next_state(tx: &Transaction<'_>, file: &ObjId) -> Result<i64, SyncError> {
    let seen = tx
        .get_all(file, STATE)?
        .iter()
        .filter_map(|(value, _)| value.as_i64())
        .max()
        .unwrap_or(DELETED);
    Ok(seen.max(DELETED) + 1)
}

fn write_content(
    tx: &mut Transaction<'_>,
    file: &ObjId,
    content: &Content,
) -> Result<(), SyncError> {
    tx.put(file, KIND, content.kind().as_str())?;
    match content {
        Content::Text(text) => {
            if let Some((Value::Object(ObjType::Text), object)) = tx.get(file, TEXT)? {
                tx.update_text(&object, text)?;
            } else {
                let object = tx.put_object(file, TEXT, ObjType::Text)?;
                tx.splice_text(&object, 0, 0, text)?;
            }
        }
        Content::Binary(hash) => tx.put(file, BLOB, hash.as_bytes().to_vec())?,
        Content::Link(target) => tx.put(file, TARGET, target.as_str())?,
    }
    Ok(())
}

/// O arquivo na linha do tempo, ou `None` se ele está apagado.
fn read_file(
    doc: &Automerge,
    id: FileId,
    file: &ObjId,
    heads: &[ChangeHash],
) -> Result<Option<File>, SyncError> {
    // Vivo se algum valor do registrador não é a exclusão: a edição vence a exclusão concorrente.
    let alive = doc
        .get_all_at(file, STATE, heads)?
        .iter()
        .any(|(value, _)| value.as_i64().is_some_and(|state| state > DELETED));
    if !alive {
        return Ok(None);
    }
    let invalid = |what: &str| SyncError::Document(format!("o arquivo {id} não tem {what}"));
    let scalar = |key: &str| -> Result<Value<'_>, SyncError> {
        doc.get_at(file, key, heads)?
            .map(|(value, _)| value)
            .ok_or_else(|| invalid(key))
    };
    let path = scalar(PATH)?
        .as_str()
        .ok_or_else(|| invalid(PATH))?
        .to_owned();
    let executable = scalar(EXECUTABLE)?
        .as_bool()
        .ok_or_else(|| invalid(EXECUTABLE))?;
    let content = read_content(doc, file, heads, scalar, invalid)?;
    Ok(Some(File {
        id,
        path,
        executable,
        content,
    }))
}

fn read_content<'a>(
    doc: &'a Automerge,
    file: &ObjId,
    heads: &[ChangeHash],
    scalar: impl Fn(&str) -> Result<Value<'a>, SyncError>,
    invalid: impl Fn(&str) -> SyncError,
) -> Result<Content, SyncError> {
    let kind: FileKind = scalar(KIND)?
        .as_str()
        .and_then(|kind| kind.parse().ok())
        .ok_or_else(|| invalid(KIND))?;
    let content = match kind {
        FileKind::Text => match doc.get_at(file, TEXT, heads)? {
            Some((Value::Object(ObjType::Text), text)) => Content::Text(doc.text_at(&text, heads)?),
            _ => return Err(invalid(TEXT)),
        },
        FileKind::Binary => Content::Binary(ContentHash::from_bytes(
            scalar(BLOB)?.as_bytes().ok_or_else(|| invalid(BLOB))?,
        )?),
        FileKind::Link => Content::Link(
            scalar(TARGET)?
                .as_str()
                .ok_or_else(|| invalid(TARGET))?
                .to_owned(),
        ),
    };
    Ok(content)
}

fn write_edit(
    tx: &mut Transaction<'_>,
    files: &ObjId,
    edit: &Edit,
    touched: &mut BTreeMap<FileId, (ObjId, bool)>,
) -> Result<(), SyncError> {
    let file = match edit {
        Edit::Create {
            id,
            path,
            executable,
            content,
        } => create_file(tx, files, *id, path, *executable, content)?,
        _ => existing(tx, files, edit.file())?,
    };
    let alive = match edit {
        Edit::Rename { path, .. } => {
            tx.put(&file, PATH, path.as_str())?;
            true
        }
        Edit::Write { content, .. } => {
            write_content(tx, &file, content)?;
            true
        }
        Edit::SetExecutable { executable, .. } => {
            tx.put(&file, EXECUTABLE, *executable)?;
            true
        }
        Edit::Delete { .. } => false,
        Edit::Create { .. } => true,
    };
    touched.insert(edit.file(), (file, alive));
    Ok(())
}

fn create_file(
    tx: &mut Transaction<'_>,
    files: &ObjId,
    id: FileId,
    path: &str,
    executable: bool,
    content: &Content,
) -> Result<ObjId, SyncError> {
    let file = tx.put_object(files, id.to_string(), ObjType::Map)?;
    tx.put(&file, PATH, path)?;
    tx.put(&file, EXECUTABLE, executable)?;
    write_content(tx, &file, content)?;
    Ok(file)
}
