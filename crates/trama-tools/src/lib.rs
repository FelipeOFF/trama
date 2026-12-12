//! As tools de arquivo (`read_file`, `list_directory`, `edit_file`, `apply_patch`), a busca
//! (`grep`) e o `terminal`, com a restauração dos marcadores de valor redigido nas tools de
//! arquivo (J38), e as fontes de redação que vêm do disco (J16 c, e).
//!
//! O crate não conhece o banco, o LLM, as chaves nem as settings (J09): o runtime e o futuro
//! `trama-remote` usam a mesma implementação (J28). Quem chama passa a raiz do checkout, o
//! conjunto de redação, o cancelamento e, no terminal, o ambiente do processo; o que depende do
//! estado da instância, como os hooks, a paginação, o sandbox e os arquivos de instrução, fica com
//! quem chama.
//!
//! O que as tools devolvem vai ao modelo, então as descrições, os resultados e os erros ficam em
//! inglês, como os textos da referência que o modelo lê.

pub mod apply_patch;
mod braces;
pub mod dotenv;
pub mod edit_file;
mod expanded;
pub mod git;
pub mod grep;
pub mod list_directory;
mod markers;
mod mutation;
mod patch;
pub mod path;
mod pty;
pub mod read_file;
pub mod regular_file;
pub mod sources;
mod symbols;
pub mod terminal;
mod walk;
mod write_file;

use std::path::{Path, PathBuf};

pub use mutation::{Reservation, reserve};

use serde::de::DeserializeOwned;
use serde_json::Value;
pub use tokio_util::sync::CancellationToken;
use trama_core::Redactions;

/// O fim do erro de uma tool de edição que não gravou nada.
pub const NO_EDITS: &str = "No edits were made.";

/// A saída de uma chamada que o cancelamento do turno interrompeu, numa tool que não grava a
/// própria saída de cancelamento.
pub const INTERRUPTED: &str = "Tool call was interrupted by the user.";

/// O tamanho máximo de uma página de saída de tool: 16 KiB de texto, cerca de 4 mil tokens.
///
/// É o tamanho de uma saída que o modelo recebe inteira. Uma saída maior fica guardada em páginas
/// deste tamanho, cortadas no fim de uma linha sempre que a linha cabe, e o modelo lê uma página
/// por chamada. O `read_file` usa o mesmo tamanho para decidir quando um arquivo é grande demais e
/// vira outline, e o terminal pagina a saída dele com ele.
pub const PAGE_SIZE: usize = 16 * 1024;

/// O nome, a descrição e o schema do input de uma tool, como o modelo os vê.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Definition {
    pub name: String,
    pub description: String,
    /// O JSON Schema do input; `{"type": "string"}` numa tool de input livre.
    pub input_schema: Value,
}

/// O checkout de uma chamada e o que ela enxerga do turno.
#[derive(Debug, Clone)]
pub struct Context {
    /// Raiz comum de reserva das edições, inclusive entre a thread do workspace e as dos
    /// repositórios internos. Não amplia o acesso a caminhos, limitado por `root`.
    pub workspace_root: PathBuf,
    /// A raiz do checkout, de onde saem os caminhos relativos. Num workspace virtual, a pasta
    /// gerenciada, que só tem os membros.
    pub root: PathBuf,
    /// Os membros do workspace virtual, numa thread na raiz dele (K33): um caminho começa pelo
    /// apelido de um membro (`api/src/x.rs`) ou é absoluto dentro de um. Vazio fora dele.
    pub members: Vec<path::Member>,
    /// The projects attached to the thread (#150), reached like members: a path starts with the
    /// alias (`api/src/x.rs`) or is absolute inside one. In a plain checkout, any other path stays
    /// in the checkout.
    pub attached: Vec<path::Member>,
    /// Onde o terminal começa, quando não é a raiz: o membro principal (K34).
    pub start: Option<PathBuf>,
    /// O conjunto de redação do momento, com que as tools de arquivo leem o arquivo redigido
    /// para trocar os marcadores do modelo pelo valor (J38).
    pub redactions: Redactions,
    /// Cancelado quando o turno é cancelado com a chamada rodando.
    pub cancel: CancellationToken,
}

/// As pastas reais em que a thread trabalha: os membros, num workspace virtual, ou a raiz.
pub fn roots<'a>(root: &'a Path, members: &'a [path::Member]) -> Vec<&'a Path> {
    trama_core::Folders::of(root, members).roots()
}

/// O que a tool devolve ao modelo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub content: String,
    /// Se a chamada falhou: o conteúdo diz por quê.
    pub is_error: bool,
    /// Os caminhos reais que a chamada leu ou gravou, de onde quem chama tira os arquivos de
    /// instrução aninhados (H16).
    pub touched: Vec<PathBuf>,
    /// O conteúdo de cada arquivo que a chamada leu ou gravou, como ela o viu, de onde quem chama
    /// tira a base das edições externas da thread (#128).
    pub seen: Vec<Seen>,
}

/// Um arquivo como a chamada o viu: o conteúdo lido ou gravado, ou nada quando ela o apagou.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    /// O caminho real.
    pub path: PathBuf,
    /// O conteúdo; `None` quando a chamada apagou o arquivo ou o moveu dali.
    pub content: Option<Vec<u8>>,
    /// Se a chamada gravou o arquivo, em vez de só lê-lo.
    pub written: bool,
    /// What a write replaced: the file's text just before it; none for a read, a removal or a
    /// new file. The line authorship (#209) compares it with `content`.
    pub before: Option<Vec<u8>>,
}

impl Seen {
    /// O arquivo que a chamada leu.
    pub const fn read(path: PathBuf, content: Vec<u8>) -> Self {
        Self {
            path,
            content: Some(content),
            written: false,
            before: None,
        }
    }

    /// The file the call wrote with the content, over `before`, what it held just before; none
    /// for a new file.
    pub const fn written(path: PathBuf, before: Option<Vec<u8>>, content: Vec<u8>) -> Self {
        Self {
            path,
            content: Some(content),
            written: true,
            before,
        }
    }

    /// O arquivo que a chamada apagou.
    pub const fn removed(path: PathBuf) -> Self {
        Self {
            path,
            content: None,
            written: true,
            before: None,
        }
    }
}

impl Output {
    pub fn ok(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: false,
            touched: Vec::new(),
            seen: Vec::new(),
        }
    }

    pub fn error(content: impl Into<String>) -> Self {
        Self {
            is_error: true,
            ..Self::ok(content)
        }
    }

    /// A saída com os caminhos reais que a chamada leu ou gravou.
    #[must_use]
    pub fn touching(mut self, touched: Vec<PathBuf>) -> Self {
        self.touched = touched;
        self
    }

    /// A saída com o conteúdo dos arquivos que a chamada leu ou gravou.
    #[must_use]
    pub fn seeing(mut self, seen: Vec<Seen>) -> Self {
        self.seen = seen;
        self
    }
}

impl From<Result<Self, String>> for Output {
    fn from(result: Result<Self, String>) -> Self {
        result.unwrap_or_else(Self::error)
    }
}

impl From<Result<String, String>> for Output {
    fn from(result: Result<String, String>) -> Self {
        match result {
            Ok(content) => Self::ok(content),
            Err(content) => Self::error(content),
        }
    }
}

/// Os arquivos comuns do checkout em `root`, pelo caminho real, como o `grep` os percorre.
///
/// Valem os filtros dele: os `.gitignore` do checkout, mesmo sem git, e sem o `.git` e o `.jj`. O
/// checkout é lido só pelos descritores dele, até os `.gitignore`, e um symlink não é seguido.
pub fn checkout_files(root: &std::path::Path) -> Result<Vec<PathBuf>, String> {
    let target = path::resolve(root, ".")?;
    let walk = walk::Walk::new(&target, &[])?;
    let mut files = Vec::new();
    walk.files(|file| {
        files.push(file.to_path_buf());
        true
    });
    Ok(files)
}

/// O input da chamada no formato da tool, ou o erro que explica ao modelo o que veio errado.
pub fn parse<T: DeserializeOwned>(input: Value) -> Result<T, String> {
    serde_json::from_value(input).map_err(|error| format!("Invalid input: {error}"))
}
