//! `grep`: busca uma regex nos arquivos do checkout, com globs, um caminho, um limite de
//! resultados (50 por padrão, até 200) e a saída por linhas ou por arquivos (H12). Uma busca com
//! até 5 resultados mostra o símbolo que envolve cada um ([`super::expanded`]).

use std::fmt::Write;
use std::fs;
use std::path::Path;

use ignore::overrides::{Override, OverrideBuilder};
use ignore::{DirEntry, WalkBuilder};
use regex::{Regex, RegexBuilder};
use serde::Deserialize;
use serde_json::{Value, json};
use trama_llm::ToolDefinition;

use super::expanded::{EXPANDED_MATCHES, Hit, expanded};
use super::path::Resolved;
use super::{Tool, ToolContext, ToolFuture, blocking, parse, path};

/// Quantos resultados a busca mostra quando o modelo não diz.
const DEFAULT_MATCHES: usize = 50;

/// O máximo de resultados que uma busca mostra.
const MAX_MATCHES: usize = 200;

/// As pastas dos sistemas de versão, que a busca nunca abre.
const VCS_FOLDERS: [&str; 2] = [".git", ".jj"];

pub struct Grep;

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

impl Tool for Grep {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "grep".to_owned(),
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

    fn summary(&self, input: &Value) -> String {
        let pattern = input["pattern"].as_str().unwrap_or_default();
        match input["path"].as_str() {
            Some(path) => format!("{pattern} in {path}"),
            None => pattern.to_owned(),
        }
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        blocking(move || search(input, &context))
    }
}

fn search(input: Value, context: &ToolContext) -> Result<String, String> {
    let input: Input = parse(input)?;
    let target = path::resolve(&context.root, &input.path)?;
    let regex = regex(&input)?;
    let walk = walker(&target, &input.globs)?;
    let limit = input
        .max_matches
        .unwrap_or(DEFAULT_MATCHES)
        .clamp(1, MAX_MATCHES);
    let mut found = Found::new(input.output_mode, limit);
    for file in walk.build().flatten() {
        if found.is_full() {
            break;
        }
        if file.file_type().is_some_and(|kind| kind.is_file()) {
            found.search(&target.shown(file.path()), file.path(), &regex);
        }
    }
    Ok(found.shown(&input.pattern))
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

/// A caminhada pelo checkout até o alvo e dentro dele, em ordem, com as regras do `.gitignore`
/// do checkout inteiro, sem as pastas de versão e sem seguir symlinks.
fn walker(target: &Resolved, globs: &[String]) -> Result<WalkBuilder, String> {
    let mut walk = WalkBuilder::new(&target.root);
    walk.standard_filters(false)
        .git_ignore(true)
        .require_git(false)
        .hidden(false)
        .parents(false)
        .follow_links(false)
        .sort_by_file_name(Ord::cmp);
    if !globs.is_empty() {
        walk.overrides(overrides(&target.root, globs)?);
    }
    let inside = target.real.clone();
    walk.filter_entry(move |entry| on_the_way(entry, &inside));
    Ok(walk)
}

/// Se a caminhada passa pela entrada: uma pasta no caminho até o alvo, ou o que está dentro dele.
fn on_the_way(entry: &DirEntry, target: &Path) -> bool {
    let vcs = VCS_FOLDERS
        .iter()
        .any(|folder| entry.file_name() == *folder);
    !vcs && (target.starts_with(entry.path()) || entry.path().starts_with(target))
}

fn overrides(root: &Path, globs: &[String]) -> Result<Override, String> {
    let mut builder = OverrideBuilder::new(root);
    for glob in globs {
        builder
            .add(glob)
            .map_err(|error| format!("`{glob}` is not a valid glob: {error}"))?;
    }
    builder
        .build()
        .map_err(|error| format!("The globs cannot be used: {error}"))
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
    fn search(&mut self, shown: &str, file: &Path, regex: &Regex) {
        let Ok(bytes) = fs::read(file) else {
            return;
        };
        if bytes.contains(&0) {
            return;
        }
        let text = String::from_utf8_lossy(&bytes);
        for (index, line) in text.lines().enumerate() {
            if self.is_full() {
                return;
            }
            if regex.is_match(line) {
                self.hits.push(Hit {
                    shown: shown.to_owned(),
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

    fn shown(self, pattern: &str) -> String {
        if self.hits.is_empty() {
            return format!("No matches for `{pattern}`.");
        }
        let more = self.is_full();
        if self.mode == OutputMode::Lines && !more && self.hits.len() <= EXPANDED_MATCHES {
            return expanded(&self.hits);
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
