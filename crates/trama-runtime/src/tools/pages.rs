//! As saídas longas de tool, guardadas com a thread em páginas (H12).
//!
//! Uma saída maior que [`PAGE_SIZE`] não vai inteira ao modelo: ela é cortada em páginas, que
//! ficam no banco com a thread sob um handle `out_…`, e o modelo recebe a primeira página com o
//! handle, ou a última, cheia, numa saída que cresce com o tempo, como a do terminal. As outras ele
//! lê com `read_tool_output`.

use trama_core::{ThreadId, TurnId};
use trama_db::RetainedOutput;

use super::ToolOutput;
use crate::RuntimeError;
use crate::bridge::Bridge;

/// O tamanho máximo de uma página de saída de tool: 16 KiB de texto, cerca de 4 mil tokens.
///
/// É o tamanho de uma saída que o modelo recebe inteira. Uma saída maior fica guardada em páginas
/// deste tamanho, cortadas no fim de uma linha sempre que a linha cabe, e o modelo lê uma página
/// por chamada. O `read_file` usa o mesmo tamanho para decidir quando um arquivo é grande demais e
/// vira outline, e o terminal pagina a saída dele com ele.
pub const PAGE_SIZE: usize = 16 * 1024;

/// As saídas guardadas da thread de um turno.
#[derive(Debug, Clone)]
pub struct Pages {
    db: Bridge,
    thread: ThreadId,
    turn: TurnId,
}

/// Uma página lida de uma saída guardada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Page {
    /// A página pedida, com o número de páginas da saída.
    Found { content: String, pages: u32 },
    /// A thread não tem saída guardada com o handle.
    Unknown,
    /// A saída existe, mas não tem a página pedida.
    OutOfRange { pages: u32 },
}

impl Pages {
    pub const fn new(db: Bridge, thread: ThreadId, turn: TurnId) -> Self {
        Self { db, thread, turn }
    }

    /// A saída como o modelo a recebe: inteira quando cabe numa página; senão, guardada em
    /// páginas, com a primeira e o handle. Se o banco recusa guardar, o modelo recebe a primeira
    /// página e o motivo.
    pub async fn shown(&self, tool_use_id: &str, output: ToolOutput) -> ToolOutput {
        self.paged(tool_use_id, output, false).await
    }

    /// Como [`Pages::shown`], com a última página no lugar da primeira: a mais recente de uma
    /// saída que cresce com o tempo, como a do terminal. As páginas são cortadas a partir do fim,
    /// para a que o modelo recebe ficar cheia.
    pub async fn latest(&self, tool_use_id: &str, output: ToolOutput) -> ToolOutput {
        self.paged(tool_use_id, output, true).await
    }

    async fn paged(&self, tool_use_id: &str, output: ToolOutput, latest: bool) -> ToolOutput {
        if output.content.len() <= PAGE_SIZE {
            return output;
        }
        let pages = if latest {
            split_from_end(&output.content)
        } else {
            split(&output.content)
        };
        let shown = if latest { pages.last() } else { pages.first() }
            .cloned()
            .unwrap_or_default();
        let note = match self.retain(tool_use_id, pages).await {
            Ok(retained) if latest => format!(
                "This output is too long for one result, so it was retained as `{}` in {} \
                 pages; this is page {}, the latest. Read the earlier pages with \
                 read_tool_output.",
                retained.handle, retained.pages, retained.pages
            ),
            Ok(retained) => format!(
                "This output is too long for one result, so it was retained as `{}` in {} \
                 pages; this is page 1. Read the others with read_tool_output.",
                retained.handle, retained.pages
            ),
            Err(error) => format!(
                "This output is too long for one result, and the rest could not be retained: \
                 {error}"
            ),
        };
        ToolOutput {
            content: noted(&shown, &note),
            is_error: output.is_error,
        }
    }

    /// A página `page`, contada de 1, da saída guardada com o handle na thread.
    pub async fn page(&self, handle: String, page: u32) -> Result<Page, RuntimeError> {
        let thread = self.thread;
        self.db
            .run(move |db| {
                let Some(output) = db.tool_output(thread, &handle)? else {
                    return Ok(Page::Unknown);
                };
                Ok(match db.tool_output_page(thread, &handle, page)? {
                    Some(content) => Page::Found {
                        content,
                        pages: output.pages,
                    },
                    None => Page::OutOfRange {
                        pages: output.pages,
                    },
                })
            })
            .await
    }

    async fn retain(
        &self,
        tool_use_id: &str,
        pages: Vec<String>,
    ) -> Result<RetainedOutput, RuntimeError> {
        let (turn, id) = (self.turn, tool_use_id.to_owned());
        self.db
            .write(self.thread, move |db, version| {
                db.retain_tool_output(turn, &id, &pages, version)
            })
            .await
    }
}

/// O conteúdo seguido de uma nota entre colchetes numa linha própria, depois de uma linha vazia.
pub fn noted(content: &str, note: &str) -> String {
    let newline = if content.ends_with('\n') { "" } else { "\n" };
    format!("{content}{newline}\n[{note}]")
}

/// O texto cortado em páginas de até [`PAGE_SIZE`] bytes. Cada corte cai no fim de uma linha
/// quando a página fica com pelo menos metade do tamanho; senão, no último caractere que cabe.
pub fn split(text: &str) -> Vec<String> {
    let mut pages = Vec::new();
    let mut rest = text;
    while rest.len() > PAGE_SIZE {
        let cut = cut_point(rest);
        pages.push(rest[..cut].to_owned());
        rest = &rest[cut..];
    }
    pages.push(rest.to_owned());
    pages
}

/// Onde termina a próxima página do texto, que é maior que uma página.
fn cut_point(text: &str) -> usize {
    let fits = (0..=PAGE_SIZE)
        .rev()
        .find(|&end| text.is_char_boundary(end))
        .unwrap_or_default();
    match text[..fits].rfind('\n') {
        Some(newline) if newline + 1 >= fits / 2 => newline + 1,
        _ => fits,
    }
}

/// O texto cortado em páginas como em [`split`], mas a partir do fim, para a última, a mais
/// recente, ficar cheia. Cada página começa no começo de uma linha quando fica com pelo menos
/// metade do tamanho; senão, no primeiro caractere que cabe.
pub fn split_from_end(text: &str) -> Vec<String> {
    let mut pages = Vec::new();
    let mut rest = text;
    while rest.len() > PAGE_SIZE {
        let start = start_point(rest);
        pages.push(rest[start..].to_owned());
        rest = &rest[..start];
    }
    pages.push(rest.to_owned());
    pages.reverse();
    pages
}

/// Onde começa a última página do texto, que é maior que uma página.
fn start_point(text: &str) -> usize {
    let fits = (text.len() - PAGE_SIZE..text.len())
        .find(|&start| text.is_char_boundary(start))
        .unwrap_or_default();
    let from = fits.saturating_sub(1);
    let line_start = text.as_bytes()[from..]
        .iter()
        .position(|&byte| byte == b'\n')
        .map(|newline| from + newline + 1);
    match line_start {
        Some(start) if text.len() - start >= (text.len() - fits) / 2 => start,
        _ => fits,
    }
}

#[cfg(test)]
#[path = "pages_tests.rs"]
mod tests;
