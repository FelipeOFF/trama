//! A base das edições externas (#128, K20 e K24): o que cada thread viu de cada arquivo das pastas
//! que ela varre, o conteúdo visto, guardado uma vez por hash, e quem gravou cada hash pela tool.
//!
//! O banco só guarda: quem varre o disco, compara e monta o bloco `<external-edits>` é o runtime.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{ThreadId, Timestamp};

use crate::stored::{non_negative, saturated};
use crate::threads::load_thread;
use crate::{Db, DbError};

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

impl Db {
    /// A base da thread na pasta, sem os conteúdos; `None` quando a thread nunca a varreu.
    pub fn external_edit_base(
        &self,
        thread: ThreadId,
        root: &Path,
    ) -> Result<Option<ExternalEditBase>, DbError> {
        let root = key(root);
        self.read(|tx| {
            load_thread(tx, thread)?;
            let head: Option<(Option<String>, Option<String>)> = tx
                .query_row(
                    "SELECT head_branch, head_commit FROM external_edit_roots
                     WHERE thread_id = ?1 AND root = ?2",
                    params![thread.as_bytes(), root],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((branch, commit)) = head else {
                return Ok(None);
            };
            let head = (branch.is_some() || commit.is_some()).then_some(GitHead { branch, commit });
            let mut statement = tx.prepare(
                "SELECT path, hash, size, mtime_ns, seen, content_hash FROM external_edit_files
                 WHERE thread_id = ?1 AND root = ?2",
            )?;
            let rows = statement.query_map(params![thread.as_bytes(), root], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, bool>(4)?,
                    row.get::<_, Option<String>>(5)?,
                ))
            })?;
            let mut files = BTreeMap::new();
            for row in rows {
                let (path, hash, size, mtime, seen, content) = row?;
                let file = BaseFile {
                    hash,
                    size: non_negative("external_edit_files.size", size)?,
                    mtime,
                    seen,
                    stored: content.is_some(),
                };
                files.insert(path, file);
            }
            Ok(Some(ExternalEditBase { head, files }))
        })
    }

    /// O conteúdo guardado com o hash, se algum arquivo visto ainda o usa.
    pub fn external_edit_content(&self, hash: &str) -> Result<Option<Vec<u8>>, DbError> {
        self.read(|tx| {
            Ok(tx
                .query_row(
                    "SELECT content FROM external_edit_contents WHERE hash = ?1",
                    [hash],
                    |row| row.get(0),
                )
                .optional()?)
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
        let root = key(root);
        self.write(|tx, clock| {
            load_thread(tx, thread)?;
            let head = change.head.clone().unwrap_or_default();
            tx.execute(
                "INSERT INTO external_edit_roots (thread_id, root, head_branch, head_commit)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (thread_id, root) DO UPDATE SET
                     head_branch = excluded.head_branch,
                     head_commit = excluded.head_commit",
                params![thread.as_bytes(), root, head.branch, head.commit],
            )?;
            apply(
                tx,
                thread,
                &root,
                &change.files,
                &change.removed,
                clock.now(),
            )?;
            collect(tx)
        })
    }

    /// Grava os arquivos que as tools da thread leram ou gravaram na pasta e tira os que elas
    /// apagaram. Numa pasta que a thread ainda não varreu, nada é gravado: a primeira varredura
    /// grava a pasta inteira. Devolve se gravou.
    pub fn record_seen_files(
        &mut self,
        thread: ThreadId,
        root: &Path,
        files: &[BaseWrite],
        removed: &[String],
    ) -> Result<bool, DbError> {
        let root = key(root);
        self.write(|tx, clock| {
            load_thread(tx, thread)?;
            let known: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM external_edit_roots WHERE thread_id = ?1 AND root = ?2",
                    params![thread.as_bytes(), root],
                    |row| row.get(0),
                )
                .optional()?;
            if known.is_none() {
                return Ok(false);
            }
            apply(tx, thread, &root, files, removed, clock.now())?;
            collect(tx)?;
            Ok(true)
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
                "SELECT f.thread_id, t.title, f.root, f.path, f.written_at
                 FROM external_edit_files f JOIN threads t ON t.id = f.thread_id
                 WHERE f.hash = ?1 AND f.written = 1 AND f.thread_id <> ?2
                 ORDER BY f.written_at DESC",
            )?;
            let rows = statement.query_map(params![hash, thread.as_bytes()], |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                ))
            })?;
            rows.map(|row| {
                let (id, title, root, path, at) = row?;
                Ok(EditWriter {
                    thread: ThreadId::from_bytes(&id)?,
                    title,
                    path: Path::new(&root).join(path),
                    at: Timestamp::from_millis(at.unwrap_or_default()),
                })
            })
            .collect()
        })
    }

    /// Apaga a base inteira da thread, como quando as edições externas são desligadas: a próxima
    /// varredura recomeça sem avisar nada. Devolve se havia base.
    pub fn clear_external_edit_base(&mut self, thread: ThreadId) -> Result<bool, DbError> {
        self.write(|tx, _| {
            let removed = erase(tx, thread)?;
            collect(tx)?;
            Ok(removed)
        })
    }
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

/// Grava os arquivos e tira os removidos da base da thread na pasta.
fn apply(
    tx: &Transaction<'_>,
    thread: ThreadId,
    root: &str,
    files: &[BaseWrite],
    removed: &[String],
    now: Timestamp,
) -> Result<(), DbError> {
    let mut content = tx.prepare_cached(
        "INSERT INTO external_edit_contents (hash, content) VALUES (?1, ?2)
         ON CONFLICT (hash) DO NOTHING",
    )?;
    let mut upsert = tx.prepare_cached(
        "INSERT INTO external_edit_files
             (thread_id, root, path, hash, size, mtime_ns, seen, content_hash, written, written_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT (thread_id, root, path) DO UPDATE SET
             seen = excluded.seen OR external_edit_files.seen,
             content_hash = CASE
                 WHEN excluded.content_hash IS NOT NULL THEN excluded.content_hash
                 WHEN external_edit_files.hash = excluded.hash THEN external_edit_files.content_hash
             END,
             written = CASE
                 WHEN excluded.written = 1 THEN 1
                 WHEN external_edit_files.hash = excluded.hash THEN external_edit_files.written
                 ELSE 0
             END,
             written_at = CASE
                 WHEN excluded.written = 1 THEN excluded.written_at
                 WHEN external_edit_files.hash = excluded.hash THEN external_edit_files.written_at
             END,
             hash = excluded.hash,
             size = excluded.size,
             mtime_ns = excluded.mtime_ns",
    )?;
    for file in files {
        if let Some(bytes) = &file.content {
            content.execute(params![file.hash, bytes])?;
        }
        upsert.execute(params![
            thread.as_bytes(),
            root,
            file.path,
            file.hash,
            saturated(file.size),
            file.mtime,
            file.seen,
            file.content.as_ref().map(|_| &file.hash),
            file.written,
            file.written.then_some(now.as_millis()),
        ])?;
    }
    let mut remove = tx.prepare_cached(
        "DELETE FROM external_edit_files WHERE thread_id = ?1 AND root = ?2 AND path = ?3",
    )?;
    for path in removed {
        remove.execute(params![thread.as_bytes(), root, path])?;
    }
    Ok(())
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
