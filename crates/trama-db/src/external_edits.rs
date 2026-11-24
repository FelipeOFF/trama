//! A base das edições externas (#128, K20 e K24): o que cada thread viu de cada arquivo das pastas
//! que ela varre, o conteúdo visto, guardado uma vez por hash, e quem gravou cada hash pela tool.
//!
//! O banco só guarda: quem varre o disco, compara e monta o bloco `<external-edits>` é o runtime.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use rusqlite::{ToSql, Transaction, params};
use trama_core::{ThreadId, Timestamp};

use crate::stored::{non_negative, saturated};
use crate::threads::load_thread;
use crate::{Db, DbError, batch};

/// O HEAD do git que a thread viu numa pasta.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitHead {
    /// A branch; `None` num HEAD destacado.
    pub branch: Option<String>,
    /// O commit; `None` num repositório sem commit.
    pub commit: Option<String>,
}

/// O que a thread viu de um arquivo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseFile {
    /// O hash do conteúdo.
    pub hash: String,
    pub size: u64,
    /// O mtime em nanossegundos da última leitura; `None` pede o hash de novo.
    pub mtime: Option<i64>,
    /// Se a thread leu ou gravou o arquivo pelas tools: só esses ganham diff.
    pub seen: bool,
    /// Se o conteúdo visto está guardado, para o diff.
    pub stored: bool,
}

/// A base de uma pasta varrida: o HEAD e os arquivos, pelo caminho relativo à pasta.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExternalEditBase {
    /// O HEAD do git da pasta; `None` fora de um repositório.
    pub head: Option<GitHead>,
    pub files: BTreeMap<String, BaseFile>,
}

/// Um arquivo que a base passa a ter como visto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseWrite {
    /// O caminho relativo à pasta, separado por `/`.
    pub path: String,
    pub hash: String,
    pub size: u64,
    pub mtime: Option<i64>,
    /// Se a thread leu ou gravou o arquivo; um arquivo visto continua visto.
    pub seen: bool,
    /// O conteúdo visto, que o diff seguinte compara; `None` quando não é guardado.
    pub content: Option<Vec<u8>>,
    /// Se o hash veio de uma gravação da tool da própria thread.
    pub written: bool,
}

/// O que muda na base de uma pasta.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BaseChange {
    /// O HEAD da pasta agora.
    pub head: Option<GitHead>,
    pub files: Vec<BaseWrite>,
    /// Os caminhos que saem da base.
    pub removed: Vec<String>,
}

/// Uma outra thread que gravou, pela tool, um arquivo com o hash procurado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditWriter {
    pub thread: ThreadId,
    pub title: Option<String>,
    /// O caminho absoluto do arquivo gravado.
    pub path: PathBuf,
    pub at: Timestamp,
}

/// A pasta como texto, a chave da base.
fn key(root: &Path) -> String {
    root.to_string_lossy().into_owned()
}

/// O que as tools de uma thread viram numa pasta: os arquivos lidos ou gravados e os apagados.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SeenFiles {
    /// A pasta.
    pub root: PathBuf,
    pub files: Vec<BaseWrite>,
    /// Os caminhos que as tools apagaram.
    pub removed: Vec<String>,
}

impl Db {
    /// A base da thread na pasta, sem os conteúdos; `None` quando a thread nunca a varreu.
    pub fn external_edit_base(
        &self,
        thread: ThreadId,
        root: &Path,
    ) -> Result<Option<ExternalEditBase>, DbError> {
        Ok(self
            .external_edit_bases(thread, &[root.to_path_buf()])?
            .pop()
            .flatten())
    }

    /// A base da thread em cada pasta, na ordem dada, numa leitura só.
    pub fn external_edit_bases(
        &self,
        thread: ThreadId,
        roots: &[PathBuf],
    ) -> Result<Vec<Option<ExternalEditBase>>, DbError> {
        let keys: Vec<String> = roots.iter().map(|root| key(root)).collect();
        self.read(|tx| {
            load_thread(tx, thread)?;
            let values: Vec<&dyn ToSql> = keys.iter().map(|key| key as &dyn ToSql).collect();
            let fixed: [&dyn ToSql; 1] = [thread.as_bytes()];
            let heads = batch::select(
                tx,
                "SELECT root, head_branch, head_commit FROM external_edit_roots
                 WHERE thread_id = ? AND root IN ({list})",
                &fixed,
                &values,
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                },
            )?;
            let mut bases: HashMap<String, ExternalEditBase> = heads
                .into_iter()
                .map(|(root, branch, commit)| {
                    let head = (branch.is_some() || commit.is_some())
                        .then_some(GitHead { branch, commit });
                    (
                        root,
                        ExternalEditBase {
                            head,
                            files: BTreeMap::new(),
                        },
                    )
                })
                .collect();
            let files = batch::select(
                tx,
                "SELECT root, path, hash, size, mtime_ns, seen, content_hash
                 FROM external_edit_files WHERE thread_id = ? AND root IN ({list})",
                &fixed,
                &values,
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, Option<i64>>(4)?,
                        row.get::<_, bool>(5)?,
                        row.get::<_, Option<String>>(6)?,
                    ))
                },
            )?;
            for (root, path, hash, size, mtime, seen, content) in files {
                let Some(base) = bases.get_mut(&root) else {
                    continue;
                };
                let file = BaseFile {
                    hash,
                    size: non_negative("external_edit_files.size", size)?,
                    mtime,
                    seen,
                    stored: content.is_some(),
                };
                base.files.insert(path, file);
            }
            Ok(keys.iter().map(|key| bases.remove(key)).collect())
        })
    }

    /// O conteúdo guardado com o hash, se algum arquivo visto ainda o usa.
    pub fn external_edit_content(&self, hash: &str) -> Result<Option<Vec<u8>>, DbError> {
        Ok(self
            .external_edit_contents(&[hash.to_owned()])?
            .remove(hash))
    }

    /// Os conteúdos guardados com os hashes, pelo hash, numa leitura só.
    pub fn external_edit_contents(
        &self,
        hashes: &[String],
    ) -> Result<HashMap<String, Vec<u8>>, DbError> {
        self.read(|tx| {
            let values: Vec<&dyn ToSql> = hashes.iter().map(|hash| hash as &dyn ToSql).collect();
            Ok(batch::select(
                tx,
                "SELECT hash, content FROM external_edit_contents WHERE hash IN ({list})",
                &[],
                &values,
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?
            .into_iter()
            .collect())
        })
    }

    /// Grava a varredura da pasta: o HEAD, os arquivos que mudaram e os que saíram. A pasta passa
    /// a ter base, e o conteúdo que nenhum arquivo visto usa mais é recolhido.
    pub fn save_external_edit_base(
        &mut self,
        thread: ThreadId,
        root: &Path,
        change: &BaseChange,
    ) -> Result<(), DbError> {
        self.save_external_edit_bases(thread, &[(root.to_path_buf(), change.clone())])
    }

    /// Grava a varredura de cada pasta, como [`Db::save_external_edit_base`], numa transação só.
    pub fn save_external_edit_bases(
        &mut self,
        thread: ThreadId,
        changes: &[(PathBuf, BaseChange)],
    ) -> Result<(), DbError> {
        self.write(|tx, clock| {
            load_thread(tx, thread)?;
            let heads: Vec<(String, GitHead)> = changes
                .iter()
                .map(|(root, change)| (key(root), change.head.clone().unwrap_or_default()))
                .collect();
            let rows: Vec<[&dyn ToSql; 4]> = heads
                .iter()
                .map(|(root, head)| {
                    [
                        thread.as_bytes() as &dyn ToSql,
                        root,
                        &head.branch,
                        &head.commit,
                    ]
                })
                .collect();
            batch::insert(
                tx,
                "external_edit_roots",
                ["thread_id", "root", "head_branch", "head_commit"],
                "ON CONFLICT (thread_id, root) DO UPDATE SET
                     head_branch = excluded.head_branch,
                     head_commit = excluded.head_commit",
                &rows,
            )?;
            for (root, change) in changes {
                apply(
                    tx,
                    thread,
                    root,
                    &change.files,
                    &change.removed,
                    clock.now(),
                )?;
            }
            collect(tx)
        })
    }

    /// Grava os arquivos que as tools da thread leram ou gravaram na pasta e tira os que elas
    /// apagaram. Numa pasta que a thread ainda não varreu, só a autoria das gravações é marcada:
    /// a primeira varredura grava a pasta inteira. Devolve se gravou a base.
    pub fn record_seen_files(
        &mut self,
        thread: ThreadId,
        root: &Path,
        files: &[BaseWrite],
        removed: &[String],
    ) -> Result<bool, DbError> {
        let seen = SeenFiles {
            root: root.to_path_buf(),
            files: files.to_vec(),
            removed: removed.to_vec(),
        };
        Ok(self.record_seen(thread, &[seen])? > 0)
    }

    /// Grava o que as tools viram em cada pasta, como [`Db::record_seen_files`], numa transação
    /// só. A autoria de cada gravação é marcada sempre, mesmo sem base, para as outras threads
    /// saberem quem gravou (K24). Devolve em quantas pastas a base foi gravada.
    pub fn record_seen(
        &mut self,
        thread: ThreadId,
        folders: &[SeenFiles],
    ) -> Result<usize, DbError> {
        self.write(|tx, clock| {
            load_thread(tx, thread)?;
            let values: Vec<String> = folders.iter().map(|folder| key(&folder.root)).collect();
            let listed: Vec<&dyn ToSql> = values.iter().map(|key| key as &dyn ToSql).collect();
            let known: BTreeSet<String> = batch::select(
                tx,
                "SELECT root FROM external_edit_roots WHERE thread_id = ? AND root IN ({list})",
                &[thread.as_bytes()],
                &listed,
                |row| row.get(0),
            )?
            .into_iter()
            .collect();
            let mut recorded = 0;
            for folder in folders {
                let root = key(&folder.root);
                if known.contains(&root) {
                    apply(
                        tx,
                        thread,
                        &folder.root,
                        &folder.files,
                        &folder.removed,
                        clock.now(),
                    )?;
                    recorded += 1;
                } else {
                    mark_writes(
                        tx,
                        thread,
                        &folder.root,
                        &folder.files,
                        &folder.removed,
                        clock.now(),
                    )?;
                }
            }
            if recorded > 0 {
                collect(tx)?;
            }
            Ok(recorded)
        })
    }

    /// As outras threads cuja tool gravou um arquivo com o hash, da gravação mais recente para a
    /// mais antiga.
    pub fn external_edit_writers(
        &self,
        thread: ThreadId,
        hash: &str,
    ) -> Result<Vec<EditWriter>, DbError> {
        self.read(|tx| {
            let mut statement = tx.prepare(
                "SELECT w.thread_id, t.title, w.path, w.written_at
                 FROM external_edit_writes w JOIN threads t ON t.id = w.thread_id
                 WHERE w.hash = ?1 AND w.thread_id <> ?2
                 ORDER BY w.written_at DESC",
            )?;
            let rows = statement.query_map(params![hash, thread.as_bytes()], read_writer)?;
            rows.map(|row| row?.into_writer()).collect()
        })
    }

    /// A outra thread cuja tool gravou por último, em cada arquivo, o conteúdo com o hash dado,
    /// pelo caminho absoluto, numa leitura só.
    pub fn external_edit_authors(
        &self,
        thread: ThreadId,
        files: &[(PathBuf, String)],
    ) -> Result<HashMap<PathBuf, EditWriter>, DbError> {
        let paths: Vec<String> = files.iter().map(|(path, _)| key(path)).collect();
        let wanted: HashMap<&str, &str> = paths
            .iter()
            .zip(files)
            .map(|(path, (_, hash))| (path.as_str(), hash.as_str()))
            .collect();
        self.read(|tx| {
            let values: Vec<&dyn ToSql> = paths.iter().map(|path| path as &dyn ToSql).collect();
            let rows = batch::select(
                tx,
                "SELECT w.thread_id, t.title, w.path, w.written_at, w.hash
                 FROM external_edit_writes w JOIN threads t ON t.id = w.thread_id
                 WHERE w.thread_id <> ? AND w.path IN ({list})",
                &[thread.as_bytes()],
                &values,
                |row| Ok((read_writer(row)?, row.get::<_, String>(4)?)),
            )?;
            let mut found: HashMap<PathBuf, EditWriter> = HashMap::new();
            for (raw, hash) in rows {
                if wanted.get(raw.path.as_str()) != Some(&hash.as_str()) {
                    continue;
                }
                let writer = raw.into_writer()?;
                let newer = found
                    .get(&writer.path)
                    .is_none_or(|current| writer.at > current.at);
                if newer {
                    found.insert(writer.path.clone(), writer);
                }
            }
            Ok(found)
        })
    }

    /// Apaga a base inteira da thread, como quando as edições externas são desligadas: a próxima
    /// varredura recomeça sem avisar nada. A autoria das gravações fica. Devolve se havia base.
    pub fn clear_external_edit_base(&mut self, thread: ThreadId) -> Result<bool, DbError> {
        self.write(|tx, _| {
            let removed = erase(tx, thread)?;
            collect(tx)?;
            Ok(removed)
        })
    }
}

/// Uma marca de autoria como a consulta a lê.
struct RawWriter {
    thread: Vec<u8>,
    title: Option<String>,
    path: String,
    at: i64,
}

impl RawWriter {
    fn into_writer(self) -> Result<EditWriter, DbError> {
        Ok(EditWriter {
            thread: ThreadId::from_bytes(&self.thread)?,
            title: self.title,
            path: PathBuf::from(self.path),
            at: Timestamp::from_millis(self.at),
        })
    }
}

fn read_writer(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawWriter> {
    Ok(RawWriter {
        thread: row.get(0)?,
        title: row.get(1)?,
        path: row.get(2)?,
        at: row.get(3)?,
    })
}

/// Apaga a base da thread; devolve se havia alguma pasta.
fn erase(tx: &Transaction<'_>, thread: ThreadId) -> Result<bool, DbError> {
    tx.execute(
        "DELETE FROM external_edit_files WHERE thread_id = ?1",
        [thread.as_bytes()],
    )?;
    let roots = tx.execute(
        "DELETE FROM external_edit_roots WHERE thread_id = ?1",
        [thread.as_bytes()],
    )?;
    Ok(roots > 0)
}

/// Grava os arquivos e tira os removidos da base da thread na pasta, em lote, e marca a autoria
/// das gravações.
fn apply(
    tx: &Transaction<'_>,
    thread: ThreadId,
    root: &Path,
    files: &[BaseWrite],
    removed: &[String],
    now: Timestamp,
) -> Result<(), DbError> {
    let root_key = key(root);
    let id = &thread.as_bytes()[..];
    let contents: Vec<[&dyn ToSql; 2]> = files
        .iter()
        .filter_map(|file| Some([&file.hash as &dyn ToSql, file.content.as_ref()?]))
        .collect();
    batch::insert(
        tx,
        "external_edit_contents",
        ["hash", "content"],
        "ON CONFLICT (hash) DO NOTHING",
        &contents,
    )?;
    let sizes: Vec<i64> = files.iter().map(|file| saturated(file.size)).collect();
    let stored: Vec<Option<&String>> = files
        .iter()
        .map(|file| file.content.as_ref().map(|_| &file.hash))
        .collect();
    let rows: Vec<[&dyn ToSql; 8]> = files
        .iter()
        .zip(&sizes)
        .zip(&stored)
        .map(|((file, size), stored)| {
            [
                &id as &dyn ToSql,
                &root_key,
                &file.path,
                &file.hash,
                size,
                &file.mtime,
                &file.seen,
                stored,
            ]
        })
        .collect();
    batch::insert(
        tx,
        "external_edit_files",
        [
            "thread_id",
            "root",
            "path",
            "hash",
            "size",
            "mtime_ns",
            "seen",
            "content_hash",
        ],
        "ON CONFLICT (thread_id, root, path) DO UPDATE SET
             seen = excluded.seen OR external_edit_files.seen,
             content_hash = CASE
                 WHEN excluded.content_hash IS NOT NULL THEN excluded.content_hash
                 WHEN external_edit_files.hash = excluded.hash THEN external_edit_files.content_hash
             END,
             hash = excluded.hash,
             size = excluded.size,
             mtime_ns = excluded.mtime_ns",
        &rows,
    )?;
    let paths: Vec<&dyn ToSql> = removed.iter().map(|path| path as &dyn ToSql).collect();
    batch::execute(
        tx,
        "DELETE FROM external_edit_files WHERE thread_id = ? AND root = ? AND path IN ({list})",
        &[&id, &root_key],
        &paths,
    )?;
    mark_writes(tx, thread, root, files, removed, now)
}

/// Marca a autoria das gravações da tool da thread, pelo caminho absoluto, e tira a dos arquivos
/// que ela apagou.
fn mark_writes(
    tx: &Transaction<'_>,
    thread: ThreadId,
    root: &Path,
    files: &[BaseWrite],
    removed: &[String],
    now: Timestamp,
) -> Result<(), DbError> {
    let id = &thread.as_bytes()[..];
    let at = now.as_millis();
    let written: Vec<(String, &String)> = files
        .iter()
        .filter(|file| file.written)
        .map(|file| (key(&root.join(&file.path)), &file.hash))
        .collect();
    let rows: Vec<[&dyn ToSql; 4]> = written
        .iter()
        .map(|(path, hash)| [&id as &dyn ToSql, path, hash, &at])
        .collect();
    batch::insert(
        tx,
        "external_edit_writes",
        ["thread_id", "path", "hash", "written_at"],
        "ON CONFLICT (thread_id, path) DO UPDATE SET
             hash = excluded.hash,
             written_at = excluded.written_at",
        &rows,
    )?;
    let gone: Vec<String> = removed.iter().map(|path| key(&root.join(path))).collect();
    let values: Vec<&dyn ToSql> = gone.iter().map(|path| path as &dyn ToSql).collect();
    batch::execute(
        tx,
        "DELETE FROM external_edit_writes WHERE thread_id = ? AND path IN ({list})",
        &[&id],
        &values,
    )
}

/// Recolhe o conteúdo que nenhum arquivo visto usa.
pub fn collect(tx: &Transaction<'_>) -> Result<(), DbError> {
    tx.execute(
        "DELETE FROM external_edit_contents WHERE NOT EXISTS
         (SELECT 1 FROM external_edit_files f WHERE f.content_hash = external_edit_contents.hash)",
        [],
    )?;
    Ok(())
}
