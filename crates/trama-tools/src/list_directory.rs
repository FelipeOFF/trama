//! `list_directory`: os filhos imediatos de uma pasta do checkout, sem descer nas subpastas.

use std::fmt::Write;
use std::io;

use rustix::fs::FileType;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Context, Definition, Output, parse, path};

/// O nome da tool.
pub const NAME: &str = "list_directory";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    #[serde(default = "root")]
    path: String,
}

fn root() -> String {
    ".".to_owned()
}

/// O nome, a descrição e o schema da tool.
pub fn definition() -> Definition {
    Definition {
        name: NAME.to_owned(),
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

/// Uma descrição curta da chamada: a pasta listada.
pub fn summary(input: &Value) -> String {
    input["path"].as_str().unwrap_or(".").to_owned()
}

/// Lista a pasta, de forma síncrona.
pub fn run(input: Value, context: &Context) -> Output {
    list(input, context).into()
}

fn list(input: Value, context: &Context) -> Result<String, String> {
    let input: Input = parse(input)?;
    if let Some(members) = path::members_at(context, &input.path)? {
        return Ok(members.iter().fold(String::new(), |mut listed, member| {
            let _ = writeln!(listed, "{}/", member.shown(&member.root));
            listed
        }));
    }
    let folder = path::resolve_in(context, &input.path)?;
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
