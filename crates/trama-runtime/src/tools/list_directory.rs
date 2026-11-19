//! `list_directory`: os filhos imediatos de uma pasta do checkout, sem descer nas subpastas.

use std::fmt::Write;
use std::io;

use rustix::fs::FileType;

use serde::Deserialize;
use serde_json::{Value, json};
use trama_llm::ToolDefinition;

use super::{Tool, ToolContext, ToolFuture, blocking, parse, path};

pub struct ListDirectory;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    #[serde(default = "root")]
    path: String,
}

fn root() -> String {
    ".".to_owned()
}

impl Tool for ListDirectory {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "list_directory".to_owned(),
            description: "Lists the files and folders directly inside a folder of the checkout, \
                          without going into subfolders. Each entry comes as a path from the \
                          checkout root, and folders end with `/`."
                .to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "The folder, relative to the checkout root. Defaults to \
                                        the root.",
                    },
                },
                "additionalProperties": false,
            }),
        }
    }

    fn summary(&self, input: &Value) -> String {
        input["path"].as_str().unwrap_or(".").to_owned()
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        blocking(move || list(input, &context))
    }
}

fn list(input: Value, context: &ToolContext) -> Result<String, String> {
    let input: Input = parse(input)?;
    let folder = path::resolve(&context.root, &input.path)?;
    let children = folder.entries(&folder.real).map_err(|error| {
        if error.kind() == io::ErrorKind::NotADirectory {
            format!("`{}` is a file; use read_file to read it.", input.path)
        } else {
            format!("`{}` cannot be listed: {error}", input.path)
        }
    })?;
    let mut entries = Vec::new();
    for entry in children {
        let mut shown = folder.shown(&entry.path);
        if entry.kind == FileType::Directory {
            shown.push('/');
        }
        entries.push(shown);
    }
    if entries.is_empty() {
        return Ok(format!("`{}` is empty.", input.path));
    }
    entries.sort();
    Ok(entries.iter().fold(String::new(), |mut listed, entry| {
        let _ = writeln!(listed, "{entry}");
        listed
    }))
}
