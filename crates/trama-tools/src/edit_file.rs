//! `edit_file`: troca trechos exatos de um arquivo do checkout, ou cria um arquivo novo, para os
//! modelos sem tool call livre (H12).
//!
//! As edições valem juntas: se uma falha, nenhuma é gravada.

use std::collections::BTreeSet;
use std::io;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::markers::Markers;
use crate::path::{self, Resolved};
use crate::{Context, Definition, INTERRUPTED, NO_EDITS, Output, Seen, mutation};

/// O nome da tool.
pub const NAME: &str = "edit_file";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    path: String,
    edits: Vec<Edit>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    old_string: String,
    new_string: String,
}

/// O nome, a descrição e o schema da tool.
pub fn definition() -> Definition {
    Definition {
        name: NAME.to_owned(),
        description:
            "Replaces exact snippets of a file in the checkout, or creates a new file.\n\n\
                          Read the file before editing it. Each `old_string` must match the file \
                          exactly, whitespace and indentation included, and appear exactly once; \
                          when it matches nowhere or in several places, the edit fails, and more \
                          surrounding context makes it unique. The line numbers that read_file \
                          shows are not part of the file: never put them in `old_string` or \
                          `new_string`.\n\n\
                          The edits apply in order and all together: if one fails, the file is \
                          left as it was. To create a file, give an empty `old_string` in the \
                          first edit and the whole content as its `new_string`. Prefer small \
                          edits to rewriting a whole file.\n\n\
                          A `[redacted:...]` marker that a read of the file showed stands for the \
                          value the file has there: copy it as is, and the edit keeps the value. \
                          A marker the file does not have fails the edit."
                .to_owned(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "The file, relative to the checkout root.",
                },
                "edits": {
                    "type": "array",
                    "minItems": 1,
                    "description": "The edits, applied in order.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "old_string": {
                                "type": "string",
                                "description": "The exact text to replace, found exactly \
                                                once in the file. Empty in the first edit \
                                                to create a new file.",
                            },
                            "new_string": {
                                "type": "string",
                                "description": "The text that takes its place; different \
                                                from `old_string`.",
                            },
                        },
                        "required": ["old_string", "new_string"],
                        "additionalProperties": false,
                    },
                },
            },
            "required": ["path", "edits"],
            "additionalProperties": false,
        }),
    }
}

/// Uma descrição curta da chamada: o caminho editado.
pub fn summary(input: &Value) -> String {
    input["path"].as_str().unwrap_or_default().to_owned()
}

/// Aplica as edições com o checkout reservado, de forma síncrona.
pub fn run(input: Value, context: &Context) -> Output {
    run_observing(input, context, &|_| {})
}

/// Calls `observe` after the write, while the checkout is still reserved.
pub fn run_observing(input: Value, context: &Context, observe: &dyn Fn(&[Seen])) -> Output {
    mutation::run(context, move |context| {
        let output = edit(input, context).map_err(|reason| format!("{reason} {NO_EDITS}"))?;
        observe(&output.seen);
        Ok(output)
    })
}

fn edit(input: Value, context: &Context) -> Result<Output, String> {
    let input: Input = serde_json::from_value(input)
        .map_err(|error| format!("The edit_file input is incomplete or malformed: {error}."))?;
    let Some(first) = input.edits.first() else {
        return Err("`edits` is empty; give at least one edit.".to_owned());
    };
    let file = path::writable_in(context, &input.path)?;
    let creating = first.old_string.is_empty();
    let current = current_text(&file, &input.path)?;
    let markers = Markers::new(&context.redactions, current.as_deref().unwrap_or_default())
        .in_checkout(&file.root);
    let edits = input
        .edits
        .iter()
        .enumerate()
        .map(|(number, edit)| restored(&markers, edit, number + 1))
        .collect::<Result<Vec<_>, _>>()?;
    let before = current.clone().filter(|_| !creating);
    let mut text = starting_text(current, &input.path, &edits[0][0])?;
    let original = text.clone();
    let skipped = usize::from(creating);
    for (number, choices) in edits.iter().enumerate().skip(skipped) {
        text = replaced(&text, choices, number + 1)?;
    }
    if !creating && text == original {
        return Err("The edits leave the file unchanged.".to_owned());
    }
    if context.cancel.is_cancelled() {
        return Err(INTERRUPTED.to_owned());
    }
    file.write(&file.real, text.as_bytes(), creating)
        .map_err(|error| format!("`{}` cannot be written: {error}", input.path))?;
    let shown = file.shown(&file.real);
    let done = if creating {
        format!("Created `{shown}`.")
    } else {
        format!("Edited `{shown}` with {} edits.", input.edits.len())
    };
    let seen = Seen::written(
        file.real.clone(),
        before.map(String::into_bytes),
        text.into_bytes(),
    );
    Ok(Output::ok(done)
        .touching(vec![file.real])
        .seeing(vec![seen]))
}

/// A edição com os marcadores trocados pelos valores que eles escondem no arquivo (J38), uma
/// para cada posição em que os do `old_string` podem cair (J55), com os do `new_string` seguindo
/// as ocorrências que ela escolheu.
fn restored(markers: &Markers<'_>, edit: &Edit, number: usize) -> Result<Vec<Edit>, String> {
    let place = |field: &'static str| move || format!("the `{field}` of edit {number}");
    markers
        .choices(&[&edit.old_string], place("old_string"))?
        .into_iter()
        .map(|mut choice| {
            Ok(Edit {
                old_string: choice.old.restore(&edit.old_string, place("old_string"))?,
                new_string: choice.new.restore(&edit.new_string, place("new_string"))?,
            })
        })
        .collect()
}

/// O texto em que as edições começam: o do arquivo, ou o da primeira edição, que cria o arquivo
/// quando o `old_string` dela é vazio.
fn starting_text(current: Option<String>, path: &str, first: &Edit) -> Result<String, String> {
    let creating = first.old_string.is_empty();
    match (current, creating) {
        (Some(text), false) => Ok(text),
        (None, true) => Ok(first.new_string.clone()),
        (Some(_), true) => Err(format!(
            "`{path}` already exists; edit it with a non-empty `old_string`."
        )),
        (None, false) => Err(format!(
            "`{path}` does not exist. To create it, give an empty `old_string` in the first edit."
        )),
    }
}

/// O texto do arquivo, ou `None` quando ele não existe.
fn current_text(file: &Resolved, path: &str) -> Result<Option<String>, String> {
    match file.read(&file.real) {
        Ok(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| format!("`{path}` is not UTF-8 text.")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("`{path}` cannot be read: {error}")),
    }
}

/// O texto com a edição `number` aplicada: a única das posições dos marcadores cujo
/// `old_string` casa, e casa uma vez.
fn replaced(text: &str, choices: &[Edit], number: usize) -> Result<String, String> {
    if choices.iter().any(|edit| edit.old_string.is_empty()) {
        return Err(format!(
            "Edit {number} has an empty `old_string`; only the first edit of a new file can."
        ));
    }
    if choices
        .iter()
        .all(|edit| edit.old_string == edit.new_string)
    {
        return Err(format!(
            "Edit {number} has the same `old_string` and `new_string`, so it changes nothing."
        ));
    }
    let mut tried = BTreeSet::new();
    let mut count = 0;
    let mut chosen = None;
    for edit in choices {
        if !tried.insert(&edit.old_string) {
            continue;
        }
        let found = text.matches(&edit.old_string).count();
        if found > 0 {
            chosen.get_or_insert(edit);
        }
        count += found;
    }
    match chosen {
        Some(edit) if count == 1 => Ok(text.replacen(&edit.old_string, &edit.new_string, 1)),
        None => Err(format!(
            "The `old_string` of edit {number} was not found in the file; read the file again \
             and copy the text exactly."
        )),
        Some(_) => Err(format!(
            "The `old_string` of edit {number} matches {count} places in the file; include more \
             surrounding context so it matches once."
        )),
    }
}
