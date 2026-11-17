//! A leitura de uma revisão git pelo `git` CLI, sem checkout: os arquivos saem do objeto do commit.

use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use trama_core::FileId;

use crate::content::Read;
use crate::{ContentHash, Edit, SyncError};

/// Os arquivos de uma revisão git, prontos para entrar numa árvore nova.
#[derive(Debug, Clone)]
pub struct Revision {
    /// O id completo do commit da revisão.
    pub commit: String,
    /// Um [`Edit::Create`] por arquivo, por caminho.
    pub edits: Vec<Edit>,
    /// Os blobs dos binários, pelo hash.
    pub blobs: Vec<(ContentHash, Vec<u8>)>,
}

/// Lê os arquivos da revisão `revision` do repositório cujo git dir é `git_dir`.
///
/// Os arquivos seguem as regras de conteúdo do disco: texto UTF-8 de até [`crate::TEXT_LIMIT`]
/// bytes, o resto binário, e links pelo alvo. Submódulos ficam de fora, e também toda pasta `.git`,
/// que só uma árvore montada à mão teria, e os caminhos de `excluded`, relativos à raiz, como o
/// marcador. Devolve `None` quando a revisão não existe ou
/// não aponta para um commit.
pub fn read_revision(
    git_dir: &Path,
    revision: &str,
    excluded: &[PathBuf],
) -> Result<Option<Revision>, SyncError> {
    let Some(commit) = resolve(git_dir, revision)? else {
        return Ok(None);
    };
    let mut entries = list(git_dir, &commit)?;
    entries.retain(|entry| {
        let path = Path::new(&entry.path);
        !excluded.iter().any(|excluded| path.starts_with(excluded))
            && !entry
                .path
                .split('/')
                .any(|part| part.eq_ignore_ascii_case(".git"))
    });
    let objects: Vec<&str> = entries.iter().map(|entry| entry.object.as_str()).collect();
    let mut contents = cat(git_dir, &objects)?.into_iter();
    let mut edits = Vec::with_capacity(entries.len());
    let mut blobs = Vec::new();
    for entry in entries {
        let bytes = contents
            .next()
            .ok_or_else(|| git_error("cat-file", "faltaram objetos na saída"))?;
        let read = match entry.mode {
            Mode::File { .. } => Read::file(bytes),
            Mode::Link => {
                Read::link(
                    String::from_utf8(bytes).map_err(|_| SyncError::NonUtf8Path {
                        path: PathBuf::from(&entry.path),
                    })?,
                )
            }
        };
        if let Some(blob) = read.blob {
            blobs.push((read.hash, blob));
        }
        edits.push(Edit::Create {
            id: FileId::new(),
            path: entry.path,
            executable: entry.mode == Mode::File { executable: true },
            content: read.content,
        });
    }
    Ok(Some(Revision {
        commit,
        edits,
        blobs,
    }))
}

/// Um arquivo da revisão, como o `ls-tree` lista.
struct TreeEntry {
    path: String,
    mode: Mode,
    object: String,
}

/// O modo de um blob na árvore do git.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// `100644` ou `100755`.
    File { executable: bool },
    /// `120000`: o conteúdo do blob é o alvo do link.
    Link,
}

/// O modo do git para um blob: `120000` é link; o resto é arquivo, executável com algum bit de
/// execução, como o git lê os modos antigos (`100664`).
fn mode(octal: &str) -> Option<Mode> {
    let mode = u32::from_str_radix(octal, 8).ok()?;
    Some(if mode == 0o120000 {
        Mode::Link
    } else {
        Mode::File {
            executable: mode & 0o111 != 0,
        }
    })
}

fn git_error(command: &str, reason: impl ToString) -> SyncError {
    SyncError::Git {
        command: command.to_owned(),
        reason: reason.to_string(),
    }
}

/// O arquivo vazio do sistema, para o git não achar config nem hooks.
const NULL_DEVICE: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

/// O `git` no repositório de `git_dir`, isolado do ambiente da pessoa.
///
/// Não herda nenhuma variável `GIT_*`, que apontaria para outro repositório, outros objetos ou
/// config extra; não lê a config global nem a do sistema, que mudam de máquina para máquina; não
/// roda hooks nem o fsmonitor; e nunca pergunta nada: entrada vazia, sem prompt de terminal e sem
/// rede, que é de onde viria um pedido de credencial.
fn git(git_dir: &Path) -> Command {
    let mut command = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"GIT_") {
            command.env_remove(key);
        }
    }
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", NULL_DEVICE)
        .env("GIT_TERMINAL_PROMPT", "0")
        // Sem buscar objetos que faltam num clone parcial, nem por outro protocolo que o local.
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "file")
        .arg("--no-pager")
        .args(["-c", &format!("core.hooksPath={NULL_DEVICE}")])
        .args(["-c", "core.fsmonitor=false"])
        .arg("--git-dir")
        .arg(git_dir)
        .stdin(Stdio::null());
    command
}

/// Roda o comando e devolve a saída; um código de saída diferente de zero vira erro com o stderr.
fn run(command: &mut Command, name: &str) -> Result<Output, SyncError> {
    let output = command.output().map_err(|error| git_error(name, error))?;
    if !output.status.success() {
        return Err(git_error(
            name,
            String::from_utf8_lossy(&output.stderr).trim(),
        ));
    }
    Ok(output)
}

/// O id completo do commit da revisão, ou `None` se ela não existe.
fn resolve(git_dir: &Path, revision: &str) -> Result<Option<String>, SyncError> {
    let output = git(git_dir)
        .args(["rev-parse", "--verify", "--quiet", "--end-of-options"])
        .arg(format!("{revision}^{{commit}}"))
        .output()
        .map_err(|error| git_error("rev-parse", error))?;
    if !output.status.success() {
        // O git sai com o mesmo código para a revisão que não existe e para a config que ele não
        // lê; só é revisão inexistente se o repositório em si abre.
        run(git(git_dir).args(["rev-parse", "--git-dir"]), "rev-parse")?;
        return Ok(None);
    }
    let commit = String::from_utf8(output.stdout).map_err(|error| git_error("rev-parse", error))?;
    Ok(Some(commit.trim().to_owned()))
}

/// Os arquivos do commit, por caminho.
fn list(git_dir: &Path, commit: &str) -> Result<Vec<TreeEntry>, SyncError> {
    let output = run(
        git(git_dir).args(["ls-tree", "-r", "-z", commit]),
        "ls-tree",
    )?;
    let mut entries = Vec::new();
    for record in output.stdout.split(|byte| *byte == 0) {
        if record.is_empty() {
            continue;
        }
        let malformed = || git_error("ls-tree", "linha fora do formato");
        let tab = record
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or_else(malformed)?;
        let meta = std::str::from_utf8(&record[..tab]).map_err(|_| malformed())?;
        let path = std::str::from_utf8(&record[tab + 1..]).map_err(|_| SyncError::NonUtf8Path {
            path: PathBuf::from(String::from_utf8_lossy(&record[tab + 1..]).into_owned()),
        })?;
        let [octal, kind, object] = meta
            .split(' ')
            .collect::<Vec<_>>()
            .try_into()
            .map_err(|_| malformed())?;
        // Um submódulo (`commit`, modo `160000`) aponta para outro repositório e fica de fora.
        if kind != "blob" {
            continue;
        }
        entries.push(TreeEntry {
            path: path.to_owned(),
            mode: mode(octal).ok_or_else(malformed)?,
            object: object.to_owned(),
        });
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

/// O conteúdo de cada objeto, na ordem pedida, por um só `cat-file --batch`.
///
/// A lista de objetos vai por um arquivo temporário, e não por pipe, para o git nunca esperar o
/// Trama ler a saída enquanto o Trama espera o git ler a entrada.
fn cat(git_dir: &Path, objects: &[&str]) -> Result<Vec<Vec<u8>>, SyncError> {
    let io = |error: std::io::Error| git_error("cat-file", error);
    let mut input = tempfile::tempfile().map_err(io)?;
    for object in objects {
        writeln!(input, "{object}").map_err(io)?;
    }
    input.seek(SeekFrom::Start(0)).map_err(io)?;
    let output = run(
        git(git_dir).args(["cat-file", "--batch"]).stdin(input),
        "cat-file",
    )?;
    let mut rest = output.stdout.as_slice();
    let mut contents = Vec::with_capacity(objects.len());
    for object in objects {
        let malformed = || git_error("cat-file", format!("saída fora do formato em {object}"));
        let newline = rest
            .iter()
            .position(|byte| *byte == b'\n')
            .ok_or_else(malformed)?;
        let header = std::str::from_utf8(&rest[..newline]).map_err(|_| malformed())?;
        let size: usize = match header.split(' ').collect::<Vec<_>>().as_slice() {
            [_, "blob", size] => size.parse().map_err(|_| malformed())?,
            _ => return Err(git_error("cat-file", format!("{object}: {header}"))),
        };
        rest = &rest[newline + 1..];
        if rest.len() < size + 1 {
            return Err(malformed());
        }
        contents.push(rest[..size].to_vec());
        rest = &rest[size + 1..];
    }
    Ok(contents)
}
