//! Os resultados de um `grep` estreito (H12): com até [`EXPANDED_MATCHES`] resultados, cada linha
//! que bate vem sob um título com o caminho e os símbolos que a envolvem, como
//! `impl Foo › fn bar`, e com as primeiras linhas do símbolo mais de dentro. Uma linha fora de
//! qualquer símbolo vem com as linhas vizinhas.
//!
//! As linhas seguem o formato do ripgrep: `12:` na linha que bate e `13-` nas outras.

use std::collections::HashMap;
use std::fmt::Write;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use super::path::Resolved;
use super::symbols::{self, Symbol};

/// Até quantos resultados uma busca vem expandida.
pub const EXPANDED_MATCHES: usize = 5;

/// Quantas linhas do começo do símbolo a expansão mostra.
const NODE_HEAD: usize = 12;

/// Quantas linhas vizinhas a expansão mostra em volta de uma linha longe do começo do símbolo.
const CONTEXT: usize = 2;

/// Uma linha que bate.
#[derive(Debug)]
pub struct Hit {
    /// O caminho como o modelo o escreve.
    pub shown: String,
    /// O arquivo no disco.
    pub file: PathBuf,
    /// A linha, contada de 1.
    pub line: usize,
    /// O texto da linha.
    pub text: String,
}

/// Os resultados expandidos, um bloco por resultado, separados por uma linha vazia.
pub fn expanded(targets: &[Resolved], hits: &[Hit]) -> String {
    let mut files: HashMap<&Path, Source> = HashMap::new();
    hits.iter()
        .map(|hit| {
            let source = files
                .entry(hit.file.as_path())
                .or_insert_with(|| Source::read(targets, &hit.file));
            block(hit, source)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// As linhas e os símbolos de um arquivo, lidos uma vez para os resultados dele.
struct Source {
    lines: Vec<String>,
    symbols: Vec<Symbol>,
}

impl Source {
    fn read(targets: &[Resolved], file: &Path) -> Self {
        let text = targets
            .iter()
            .find(|target| file.starts_with(&target.root))
            .and_then(|target| target.read(file).ok())
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default();
        Self {
            symbols: symbols::symbols(file, &text),
            lines: text.lines().map(str::to_owned).collect(),
        }
    }
}

fn block(hit: &Hit, source: &Source) -> String {
    let chain = symbols::enclosing(&source.symbols, hit.line);
    let mut shown = format!("## {}:{}", hit.shown, hit.line);
    for symbol in &chain {
        let _ = write!(shown, " › {}", symbol.label);
    }
    shown.push('\n');
    let (start, end) = chain.last().map_or_else(
        || {
            let last = source.lines.len().max(hit.line);
            (
                hit.line.saturating_sub(CONTEXT).max(1),
                last.min(hit.line + CONTEXT),
            )
        },
        |node| (node.start, node.end),
    );
    let mut count = 0;
    for (index, range) in window(start, end, hit.line).into_iter().enumerate() {
        if index > 0 {
            shown.push_str("…\n");
        }
        for line in range {
            let text = if line == hit.line {
                hit.text.as_str()
            } else {
                source.lines.get(line - 1).map_or("", String::as_str)
            };
            let mark = if line == hit.line { ':' } else { '-' };
            let _ = writeln!(shown, "{line}{mark}{text}");
            count += 1;
        }
    }
    if let Some(node) = chain.last() {
        let hidden = (node.end + 1 - node.start).saturating_sub(count);
        if hidden > 0 {
            let _ = writeln!(
                shown,
                "({hidden} more lines in `{}`; read the file to see the rest)",
                node.label
            );
        }
    }
    shown
}

/// Os trechos de `start..=end` que mostram a linha `line`: o começo, quando ela está nele; senão,
/// as três primeiras linhas e as vizinhas dela.
#[allow(
    clippy::single_range_in_vec_init,
    reason = "False positive: the function returns a list of ranges, and this branch has only one."
)]
fn window(start: usize, end: usize, line: usize) -> Vec<RangeInclusive<usize>> {
    if line < start + NODE_HEAD {
        vec![start..=end.min(start + NODE_HEAD - 1)]
    } else {
        vec![start..=start + 2, line - CONTEXT..=end.min(line + CONTEXT)]
    }
}
