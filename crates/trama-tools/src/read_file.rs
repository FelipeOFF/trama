//! `read_file`: as linhas de um arquivo do checkout, numeradas, inteiras ou num intervalo.
//!
//! Quem chama anexa os arquivos de instrução aninhados da pasta dele (H16). Um arquivo maior que
//! uma página, lido sem intervalo, vem como outline: os símbolos e as linhas de cada um (H12). Sem
//! símbolos, ele vem inteiro, em páginas.

use std::fmt::Write;
use std::io;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::symbols::{self, Symbol};
use crate::{Context, Definition, Output, PAGE_SIZE, Seen, parse, path};

/// O nome da tool.
pub const NAME: &str = "read_file";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    path: String,
    start_line: Option<usize>,
    end_line: Option<usize>,
}

/// O nome, a descrição e o schema da tool.
pub fn definition() -> Definition {
    Definition {
        name: NAME.to_owned(),
        description: "Reads a text file from the checkout. Each line comes prefixed with its \
                          number, so later calls can ask for a line range.\n\nFor large files, \
                          this tool returns a file outline with symbol names and line numbers \
                          instead of the full content. This outline IS a successful response: \
                          use the line numbers to read specific sections with start_line and \
                          end_line. Do NOT retry reading the same file without line numbers if \
                          you receive an outline."
            .to_owned(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "The file, relative to the checkout root.",
                },
                "start_line": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "The first line to read, counting from 1. Defaults to the \
                                    first line.",
                },
                "end_line": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "The last line to read, inclusive. Defaults to the last \
                                    line.",
                },
            },
            "required": ["path"],
            "additionalProperties": false,
        }),
    }
}

/// Uma descrição curta da chamada: o caminho lido.
pub fn summary(input: &Value) -> String {
    input["path"].as_str().unwrap_or_default().to_owned()
}

/// Lê o arquivo, de forma síncrona.
pub fn run(input: Value, context: &Context) -> Output {
    let file = input["path"]
        .as_str()
        .and_then(|shown| path::resolve_in(context, shown).ok());
    match read(input, context) {
        Ok((shown, bytes)) => match file {
            Some(file) => Output::ok(shown)
                .touching(vec![file.real.clone()])
                .seeing(vec![Seen::read(file.real, bytes)]),
            None => Output::ok(shown),
        },
        Err(error) => Output::error(error),
    }
}

/// O que o modelo recebe e o conteúdo lido.
fn read(input: Value, context: &Context) -> Result<(String, Vec<u8>), String> {
    let input: Input = parse(input)?;
    let file = path::resolve_in(context, &input.path)?;
    let bytes = file.read(&file.real).map_err(|error| match error.kind() {
        io::ErrorKind::IsADirectory => format!(
            "`{}` is a directory; use list_directory to see what it holds.",
            input.path
        ),
        _ => format!("`{}` cannot be read: {error}", input.path),
    })?;
    let shown = shown(&input, &file, &bytes)?;
    Ok((shown, bytes))
}

/// O texto que o modelo recebe do arquivo: as linhas pedidas, o outline ou o aviso de vazio.
fn shown(input: &Input, file: &path::Resolved, bytes: &[u8]) -> Result<String, String> {
    let text = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return Ok(format!("`{}` is empty.", input.path));
    }
    if input.start_line.is_none() && input.end_line.is_none() && bytes.len() > PAGE_SIZE {
        let symbols = symbols::symbols(&file.real, &text);
        if !symbols.is_empty() {
            return Ok(outline(&input.path, &symbols));
        }
    }
    let (start, end) = range(input, lines.len())?;
    Ok(numbered(&lines, start, end))
}

/// O intervalo pedido, em linhas contadas a partir de 1, com o fim incluído e limitado ao fim do
/// arquivo.
fn range(input: &Input, total: usize) -> Result<(usize, usize), String> {
    let start = input.start_line.unwrap_or(1).max(1);
    if let Some(end) = input.end_line
        && end < start
    {
        return Err(format!(
            "end_line ({end}) comes before start_line ({start})."
        ));
    }
    if start > total {
        return Err(format!(
            "start_line {start} is past the end of `{}`, which has {total} lines.",
            input.path
        ));
    }
    Ok((start, input.end_line.unwrap_or(total).min(total)))
}

/// O outline do arquivo: cada símbolo com as linhas dele, recuado pelo aninhamento.
fn outline(path: &str, symbols: &[Symbol]) -> String {
    let mut shown = format!(
        "`{path}` is too large to read at once, so this is its outline, with the lines of each \
         symbol. Read the lines you need with start_line and end_line.\n\n"
    );
    for symbol in symbols {
        let indent = "  ".repeat(symbol.depth);
        let label = &symbol.label;
        let _ = if symbol.start == symbol.end {
            writeln!(shown, "{indent}{label} (line {})", symbol.start)
        } else {
            writeln!(
                shown,
                "{indent}{label} (lines {}-{})",
                symbol.start, symbol.end
            )
        };
    }
    shown
}

/// As linhas como no `cat -n`: o número alinhado à direita em 6 colunas, um tab e a linha.
fn numbered(lines: &[&str], start: usize, end: usize) -> String {
    let mut shown = String::new();
    for (number, line) in lines
        .iter()
        .enumerate()
        .map(|(index, line)| (index + 1, line))
    {
        if (start..=end).contains(&number) {
            let _ = writeln!(shown, "{number:>6}\t{line}");
        }
    }
    shown
}
