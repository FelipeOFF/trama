//! `grep`: busca uma regex nos arquivos do checkout.
//!
//! A busca aceita globs, um caminho, um limite de resultados (50 por padrão, até 200) e a saída
//! por linhas ou por arquivos (H12). Uma busca com até 5 resultados mostra o símbolo que envolve
//! cada um, como em `expanded`.

use std::fmt::Write;
use std::path::Path;

use regex::{Regex, RegexBuilder};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::expanded::{EXPANDED_MATCHES, Hit, expanded};
use crate::path::Resolved;
use crate::walk::Walk;
use crate::{Context, Definition, Output, parse, path};

/// O nome da tool.
pub const NAME: &str = "grep";

/// Quantos resultados a busca mostra quando o modelo não diz.
const DEFAULT_MATCHES: usize = 50;

/// O máximo de resultados que uma busca mostra.
const MAX_MATCHES: usize = 200;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    pattern: String,
    #[serde(default)]
    globs: Vec<String>,
    #[serde(default = "root")]
    path: String,
    max_matches: Option<usize>,
    #[serde(default)]
    output_mode: OutputMode,
    #[serde(default = "yes")]
    case_sensitive: bool,
    #[serde(default)]
    literal: bool,
}

fn root() -> String {
    ".".to_owned()
}

const fn yes() -> bool {
    true
}

/// O que a busca mostra de cada resultado.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum OutputMode {
    /// Cada linha que bate, com o caminho e o número.
    #[default]
    Lines,
    /// Só os caminhos dos arquivos com alguma linha que bate.
    Files,
}

/// O nome, a descrição e o schema da tool.
pub fn definition() -> Definition {
    Definition {
        name: NAME.to_owned(),
        description: "Searches the files of the checkout for a regular expression (Rust regex \
                          syntax), skipping what .gitignore ignores. Each match comes as \
                          `path:line:text`, or only the paths with output_mode `files`. When a \
                          search finds 5 or fewer matches, each match is shown under a heading \
                          naming its enclosing symbols (e.g. `impl Foo › fn bar`) and expanded \
                          to the first lines of its enclosing symbol, with `12:` on the matching \
                          line and `13-` on the others."
            .to_owned(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "pattern": {
                    "type": "string",
                    "description": "The regular expression, or plain text with `literal`.",
                },
                "globs": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Only search files that match one of these globs, such \
                                    as `*.rs`; a glob that starts with `!` skips the files \
                                    it matches.",
                },
                "path": {
                    "type": "string",
                    "description": "A folder or file to search, relative to the checkout \
                                    root. Defaults to the whole checkout.",
                },
                "max_matches": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_MATCHES,
                    "description": "How many matches to show: 50 by default, at most 200.",
                },
                "output_mode": {
                    "type": "string",
                    "enum": ["lines", "files"],
                    "description": "`lines` shows each matching line; `files` only the \
                                    paths of the files with a match.",
                },
                "case_sensitive": {
                    "type": "boolean",
                    "description": "Whether letter case must match. Defaults to true.",
                },
                "literal": {
                    "type": "boolean",
                    "description": "Search the pattern as plain text, not as a regular \
                                    expression.",
                },
            },
            "required": ["pattern"],
            "additionalProperties": false,
        }),
    }
}

/// Uma descrição curta da chamada: o padrão e, quando há, o caminho.
pub fn summary(input: &Value) -> String {
    let pattern = input["pattern"].as_str().unwrap_or_default();
    match input["path"].as_str() {
        Some(path) => format!("{pattern} in {path}"),
        None => pattern.to_owned(),
    }
}

/// Faz a busca, de forma síncrona.
pub fn run(input: Value, context: &Context) -> Output {
    search(input, context).into()
}

fn search(input: Value, context: &Context) -> Result<String, String> {
    let input: Input = parse(input)?;
    // Na raiz de um workspace virtual, a busca percorre os membros, um depois do outro.
    let targets = match path::members_at(context, &input.path)? {
        Some(members) => members,
        None => vec![path::resolve_in(context, &input.path)?],
    };
    let regex = regex(&input)?;
    let limit = input
        .max_matches
        .unwrap_or(DEFAULT_MATCHES)
        .clamp(1, MAX_MATCHES);
    let mut found = Found::new(input.output_mode, limit);
    for target in &targets {
        let walk = Walk::new(target, &input.globs)?;
        walk.files(|file| {
            found.search(target, file, &regex);
            !found.is_full()
        });
        if found.is_full() {
            break;
        }
    }
    Ok(found.shown(&targets, &input.pattern))
}

fn regex(input: &Input) -> Result<Regex, String> {
    let pattern = if input.literal {
        regex::escape(&input.pattern)
    } else {
        input.pattern.clone()
    };
    RegexBuilder::new(&pattern)
        .case_insensitive(!input.case_sensitive)
        .build()
        .map_err(|error| format!("`{}` is not a valid regex: {error}", input.pattern))
}

/// O que a busca achou até aqui, até um resultado além do limite, que diz que há mais.
struct Found {
    mode: OutputMode,
    limit: usize,
    hits: Vec<Hit>,
}

impl Found {
    const fn new(mode: OutputMode, limit: usize) -> Self {
        Self {
            mode,
            limit,
            hits: Vec::new(),
        }
    }

    const fn is_full(&self) -> bool {
        self.hits.len() > self.limit
    }

    /// Busca no arquivo. Um arquivo que não dá para ler ou que é binário fica de fora.
    fn search(&mut self, target: &Resolved, file: &Path, regex: &Regex) {
        let Ok(bytes) = target.read(file) else {
            return;
        };
        if bytes.contains(&0) {
            return;
        }
        let shown = target.shown(file);
        let text = String::from_utf8_lossy(&bytes);
        for (index, line) in text.lines().enumerate() {
            if self.is_full() {
                return;
            }
            if regex.is_match(line) {
                self.hits.push(Hit {
                    shown: shown.clone(),
                    file: file.to_path_buf(),
                    line: index + 1,
                    text: line.to_owned(),
                });
                if self.mode == OutputMode::Files {
                    return;
                }
            }
        }
    }

    fn shown(self, targets: &[Resolved], pattern: &str) -> String {
        if self.hits.is_empty() {
            return format!("No matches for `{pattern}`.");
        }
        let more = self.is_full();
        if self.mode == OutputMode::Lines && !more && self.hits.len() <= EXPANDED_MATCHES {
            return expanded(targets, &self.hits);
        }
        let mut listed =
            self.hits
                .iter()
                .take(self.limit)
                .fold(String::new(), |mut listed, hit| {
                    let _ = match self.mode {
                        OutputMode::Lines => {
                            writeln!(listed, "{}:{}:{}", hit.shown, hit.line, hit.text)
                        }
                        OutputMode::Files => writeln!(listed, "{}", hit.shown),
                    };
                    listed
                });
        if more {
            let _ = writeln!(
                listed,
                "\nShowing the first {} matches; there are more. Narrow the search, or raise \
                 max_matches (up to {MAX_MATCHES}).",
                self.limit
            );
        }
        listed
    }
}

#[cfg(test)]
#[path = "grep_tests.rs"]
mod tests;
