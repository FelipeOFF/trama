//! `apply_patch`: aplica um patch de texto livre aos arquivos do checkout, para os modelos com
//! tool call livre (H12).
//!
//! O patch inteiro é conferido antes de gravar: um trecho que não acha as linhas que espera no
//! arquivo como ele está agora (conteúdo velho), ou que as acha em mais de um lugar, recusa o
//! patch sem mexer em nada.

use std::collections::HashSet;
use std::fmt::Write;
use std::io;
use std::path::PathBuf;

use serde_json::{Value, json};

use crate::markers::Markers;
use crate::patch::{self, Chunk, Section};
use crate::path::{self, Resolved};
use crate::{Context, Definition, INTERRUPTED, NO_EDITS, Output, Seen, mutation};

/// O nome da tool.
pub const NAME: &str = "apply_patch";

const DESCRIPTION: &str = "Edits files in the checkout with a patch. This is a FREEFORM tool: \
send the patch itself as plain text, never wrapped in JSON.

The patch starts with `*** Begin Patch`, ends with `*** End Patch`, and has one section per file \
in between. Each section starts with one of these headers:

*** Add File: <path> - creates a file; every line after it starts with `+` and is a line of the \
new file.
*** Delete File: <path> - deletes a file; nothing follows it.
*** Update File: <path> - changes a file in place; a `*** Move to: <new path>` line right after \
it also renames the file.

An update has one or more chunks. A chunk shows the lines it changes, each prefixed with `-` \
(removed) or `+` (added), with 3 lines of unchanged context before and after, each prefixed with \
a space. Start each chunk with `@@`; when the context alone could match more than one place, \
put the line just before the chunk after it, as in `@@ def greet():`, so the chunk matches once. \
A chunk that ends the file can close with `*** End of File`.

Example:

*** Begin Patch
*** Add File: hello.txt
+Hello world
*** Update File: src/app.py
*** Move to: src/main.py
@@ def greet():
-print(\"Hi\")
+print(\"Hello, world!\")
*** Delete File: obsolete.txt
*** End Patch

For a pure rename, use an Update File section with `*** Move to:` and no chunks. Paths are \
relative to the checkout root. The whole patch is checked against the files as they are now \
before anything is written: a chunk whose lines are not in the file is stale and refuses the \
patch, so read the file again and make a new patch instead of retrying the same one.

A `[redacted:...]` marker that a read of the file showed stands for the value the file has there: \
copy it as is, and the patch keeps the value. A marker the file does not have fails the patch.";

/// O nome, a descrição e o schema da tool, de input livre: o modelo manda o patch como texto.
pub fn definition() -> Definition {
    Definition {
        name: NAME.to_owned(),
        description: DESCRIPTION.to_owned(),
        input_schema: json!({ "type": "string" }),
    }
}

/// Uma descrição curta da chamada: os caminhos que o patch muda.
pub fn summary(input: &Value) -> String {
    let sections = input.as_str().and_then(|text| patch::parse(text).ok());
    sections
        .unwrap_or_default()
        .iter()
        .map(Section::path)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Aplica o patch com o checkout reservado, de forma síncrona.
pub fn run(input: Value, context: &Context) -> Output {
    run_observing(input, context, &|_| {})
}

/// Calls `observe` after the patch, while the checkout is still reserved.
pub fn run_observing(input: Value, context: &Context, observe: &dyn Fn(&[Seen])) -> Output {
    mutation::run(context, move |context| {
        let output = apply(input, context)?;
        observe(&output.seen);
        Ok(output)
    })
}

/// O que um patch conferido faz com um arquivo.
enum Change {
    /// Grava o arquivo com o texto: um arquivo novo, ou o que existe, no lugar.
    Write {
        file: Resolved,
        text: String,
        /// The file's text before the patch; none for a new file.
        before: Option<String>,
    },
    Remove {
        file: Resolved,
    },
    /// Grava o texto, se ele mudou, e move o arquivo.
    Move {
        file: Resolved,
        text: Option<String>,
        /// The file's text before the patch.
        before: String,
        /// O texto que o arquivo tem no destino.
        moved: String,
        to: Resolved,
    },
}

fn apply(input: Value, context: &Context) -> Result<Output, String> {
    let Value::String(text) = input else {
        return Err(format!(
            "apply_patch takes the patch as plain text, not as JSON. {NO_EDITS}"
        ));
    };
    let changes = plan(&text, context).map_err(|reason| format!("{reason} {NO_EDITS}"))?;
    let mut applied = String::new();
    for (done, change) in changes.iter().enumerate() {
        let result = if context.cancel.is_cancelled() {
            Err(io::Error::new(io::ErrorKind::Interrupted, INTERRUPTED))
        } else {
            write(change)
        };
        if let Err(error) = result {
            let rest: Vec<String> = changes[done + 1..].iter().map(line).collect();
            let message = format!(
                "Partially applied patch: {} failed: {error}.\n\nApplied:\n{applied}\nNot \
                 applied:\n{}",
                line(change),
                rest.join("\n")
            );
            return Ok(Output::error(message)
                .touching(touched(&changes[..=done]))
                .seeing(seen(&changes[..done])));
        }
        let _ = writeln!(applied, "{}", line(change));
    }
    Ok(Output::ok(format!("Applied the patch:\n{applied}"))
        .touching(touched(&changes))
        .seeing(seen(&changes)))
}

/// O que as mudanças aplicadas deixaram em cada arquivo.
fn seen(changes: &[Change]) -> Vec<Seen> {
    changes
        .iter()
        .flat_map(|change| match change {
            Change::Write { file, text, before } => vec![Seen::written(
                file.real.clone(),
                before.clone().map(String::into_bytes),
                text.clone().into_bytes(),
            )],
            Change::Remove { file } => vec![Seen::removed(file.real.clone())],
            Change::Move {
                file,
                before,
                moved,
                to,
                ..
            } => vec![
                Seen::removed(file.real.clone()),
                Seen::written(
                    to.real.clone(),
                    Some(before.clone().into_bytes()),
                    moved.clone().into_bytes(),
                ),
            ],
        })
        .collect()
}

/// Os caminhos reais que o patch tocou: os arquivos e, num movimento, também o destino.
fn touched(changes: &[Change]) -> Vec<PathBuf> {
    changes
        .iter()
        .flat_map(|change| match change {
            Change::Write { file, .. } | Change::Remove { file } => vec![file.real.clone()],
            Change::Move { file, to, .. } => vec![file.real.clone(), to.real.clone()],
        })
        .collect()
}

/// As mudanças do patch, conferidas contra os arquivos como estão agora, sem gravar nada.
fn plan(text: &str, context: &Context) -> Result<Vec<Change>, String> {
    let sections = patch::parse(text)?;
    let mut touched = HashSet::new();
    let mut changes = Vec::new();
    for section in sections {
        let paths = match &section {
            Section::Update {
                path, to: Some(to), ..
            } => vec![path.clone(), to.clone()],
            section => vec![section.path().to_owned()],
        };
        for path in paths {
            let file = path::writable_in(context, &path)?;
            if !touched.insert(file.real) {
                return Err(format!(
                    "`{path}` appears in more than one section; put all its changes in one."
                ));
            }
        }
        changes.push(change(section, context)?);
    }
    Ok(changes)
}

fn change(section: Section, context: &Context) -> Result<Change, String> {
    match section {
        Section::Add { path, lines } => added(context, &path, &lines),
        Section::Delete { path } => {
            let file = path::writable_in(context, &path)?;
            read(&file, &path)?;
            Ok(Change::Remove { file })
        }
        Section::Update { path, to, chunks } => {
            let file = path::writable_in(context, &path)?;
            let current = read(&file, &path)?;
            let markers = Markers::new(&context.redactions, &current).in_checkout(&file.root);
            let chunks = restored(&markers, &path, &chunks)?;
            // Os trechos já trazem os valores no lugar dos marcadores: um erro que cita uma linha
            // deles, como o `@@` que não casa, sai redigido pela própria tool.
            let text = patch::apply_choosing(&path, &current, &chunks)
                .map_err(|error| context.redactions.text(&error).into_owned())?;
            if to.is_none() && text == current {
                return Err(format!("The patch leaves `{path}` unchanged."));
            }
            match to {
                Some(to) => Ok(Change::Move {
                    file,
                    text: (!chunks.is_empty()).then(|| text.clone()),
                    before: current,
                    moved: text,
                    to: absent(context, &to)?,
                }),
                None => Ok(Change::Write {
                    file,
                    text,
                    before: Some(current),
                }),
            }
        }
    }
}

/// O arquivo novo de um `*** Add File`. Como o arquivo ainda não existe, um marcador nas linhas
/// dele não tem correspondência e recusa o patch (J38).
fn added(context: &Context, path: &str, lines: &[String]) -> Result<Change, String> {
    let file = absent(context, path)?;
    let markers = Markers::new(&context.redactions, "").in_checkout(&file.root);
    let mut side = markers.side();
    let lines = lines
        .iter()
        .map(|line| side.restore(line, || format!("`*** Add File: {path}`")))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Change::Write {
        file,
        text: patch::added(&lines),
        before: None,
    })
}

/// Os trechos com os marcadores trocados pelos valores que eles escondem no arquivo (J38): o `@@`
/// e as linhas de contexto e as que saem como o trecho antigo, e as linhas de contexto e as que
/// entram como o texto novo, como o `new_string` do `edit_file`, cada lado de cada trecho
/// numerado do primeiro. Cada trecho tem uma forma para cada posição em
/// que os marcadores do trecho antigo podem cair (J55), com o texto novo seguindo a escolha dela.
fn restored(
    markers: &Markers<'_>,
    path: &str,
    chunks: &[Chunk],
) -> Result<Vec<Vec<Chunk>>, String> {
    chunks
        .iter()
        .enumerate()
        .map(|(index, chunk)| {
            let place = || format!("chunk {} of `{path}`", index + 1);
            let old: Vec<&str> = chunk
                .anchor
                .iter()
                .chain(&chunk.old)
                .map(String::as_str)
                .collect();
            markers
                .choices(&old, place)?
                .into_iter()
                .map(|mut choice| {
                    chunk.mapped(
                        |line| choice.old.restore(line, place),
                        |line| choice.new.restore(line, place),
                    )
                })
                .collect()
        })
        .collect()
}

/// Um caminho para um arquivo novo, que ainda não pode existir.
fn absent(context: &Context, path: &str) -> Result<Resolved, String> {
    let file = path::writable_in(context, path)?;
    if std::fs::symlink_metadata(&file.real).is_ok() {
        return Err(format!(
            "`{path}` already exists; change it with `*** Update File:` instead."
        ));
    }
    Ok(file)
}

/// O texto atual de um arquivo que o patch muda ou apaga.
fn read(file: &Resolved, path: &str) -> Result<String, String> {
    let bytes = file.read(&file.real).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => format!("`{path}` does not exist."),
        _ => format!("`{path}` cannot be read: {error}"),
    })?;
    String::from_utf8(bytes).map_err(|_| format!("`{path}` is not UTF-8 text."))
}

fn write(change: &Change) -> io::Result<()> {
    match change {
        Change::Write { file, text, before } => {
            file.write(&file.real, text.as_bytes(), before.is_none())
        }
        Change::Remove { file } => file.remove(&file.real),
        Change::Move { file, text, to, .. } => {
            if let Some(text) = text {
                file.write(&file.real, text.as_bytes(), false)?;
            }
            file.rename(&file.real, to, &to.real)
        }
    }
}

/// A linha do resumo de uma mudança: a letra dela e o caminho.
fn line(change: &Change) -> String {
    let shown = |file: &Resolved| file.shown(&file.real);
    match change {
        Change::Write {
            file, before: None, ..
        } => format!("A {}", shown(file)),
        Change::Write { file, .. } => format!("M {}", shown(file)),
        Change::Remove { file } => format!("D {}", shown(file)),
        Change::Move { file, to, .. } => format!("R {} -> {}", shown(file), shown(to)),
    }
}

#[cfg(test)]
#[path = "apply_patch_tests.rs"]
mod tests;
