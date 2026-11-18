//! `read_file`: as linhas de um arquivo do checkout, numeradas, inteiras ou num intervalo, com os
//! arquivos de instrução aninhados da pasta dele (H16).

use std::fmt::Write;
use std::io;

use serde::Deserialize;
use serde_json::{Value, json};
use trama_llm::ToolDefinition;

use super::{Tool, ToolContext, ToolFuture, blocking, parse, path};

pub struct ReadFile;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    path: String,
    start_line: Option<usize>,
    end_line: Option<usize>,
}

impl Tool for ReadFile {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "read_file".to_owned(),
            description: "Reads a text file from the checkout. Each line comes prefixed with its \
                          number, so later calls can ask for a line range."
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

    fn summary(&self, input: &Value) -> String {
        input["path"].as_str().unwrap_or_default().to_owned()
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        blocking(move || {
            let file = input["path"]
                .as_str()
                .and_then(|shown| path::resolve(&context.root, shown).ok());
            let shown = read(input, &context)?;
            let touched: Vec<_> = file.into_iter().map(|file| file.real).collect();
            Ok(context.instructions.attach(shown, &touched))
        })
    }
}

fn read(input: Value, context: &ToolContext) -> Result<String, String> {
    let input: Input = parse(input)?;
    let file = path::resolve(&context.root, &input.path)?;
    let bytes = file.read(&file.real).map_err(|error| match error.kind() {
        io::ErrorKind::IsADirectory => format!(
            "`{}` is a directory; use list_directory to see what it holds.",
            input.path
        ),
        _ => format!("`{}` cannot be read: {error}", input.path),
    })?;
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return Ok(format!("`{}` is empty.", input.path));
    }
    let (start, end) = range(&input, lines.len())?;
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
