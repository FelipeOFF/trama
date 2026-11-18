//! O prompt de sistema do turno de provider (H30), montado no início de cada turno: a base escrita
//! pelo Trama, o modelo, o checkout e os repositórios dele, as regras (H16) e o ambiente local.
//! Não leva data, sistema operacional nem estado do git.

use std::path::{Path, PathBuf};

use trama_core::{ModelRef, ThreadId, Turn};
use trama_db::{Db, DbError};

use crate::RuntimeError;
use crate::instructions::{Instruction, Instructions};
use crate::nested::NestedInstructions;
use crate::runtime::Inner;

/// A base, escrita do zero para o Trama (ADR 0001).
const BASE: &str = include_str!("system_prompt/base.md");

const RULES_INTRO: &str = "Follow these instruction files. The person's own files come first and \
                           the project's after them; where they disagree, the project's file wins.";

const ENVIRONMENT: &str = "This session runs locally, on the person's computer. Commands and \
                           file edits take effect there directly.";

/// Onde a thread trabalha: a raiz do checkout e a pasta de cada repositório que ela enxerga.
struct Place {
    root: PathBuf,
    repositories: Vec<PathBuf>,
}

/// O prompt de sistema do turno e os arquivos aninhados que as tools podem anexar, sem os que o
/// prompt já leva.
pub async fn for_turn(
    inner: &Inner,
    turn: &Turn,
) -> Result<(String, NestedInstructions), RuntimeError> {
    let thread = turn.thread_id;
    let mut place = inner.db.run(move |db| place(db, thread)).await?;
    let model = turn.model.clone();
    let instance = inner.instance.dir().to_path_buf();
    let home = inner.home.clone();
    tokio::task::spawn_blocking(move || {
        // Um repositório cuja pasta sumiu não entra no prompt.
        place.repositories.retain(|dir| dir.is_dir());
        let roots: Vec<_> = std::iter::once(&place.root)
            .chain(&place.repositories)
            .map(PathBuf::as_path)
            .collect();
        let instructions = Instructions::load(&instance, home.as_deref(), &roots);
        let nested = NestedInstructions::new(
            &place.root,
            &place.repositories,
            instructions.loaded.iter().cloned(),
        );
        (assemble(&model, &place, &instructions), nested)
    })
    .await
    .map_err(|_| RuntimeError::Stopped)
}

/// A raiz do checkout da thread e as pastas dos repositórios dela. Num checkout de repositório, a
/// pasta do repositório é a própria raiz; no checkout da raiz do workspace, cada repositório fica
/// no caminho dele sob a raiz.
fn place(db: &Db, thread: ThreadId) -> Result<Place, DbError> {
    let scope = db.thread_scope(thread)?;
    let record = db.thread(thread)?;
    let own = db
        .checkouts(record.workspace_id)?
        .into_iter()
        .find(|checkout| checkout.id == record.checkout_id)
        .and_then(|checkout| checkout.repository_id);
    let repositories = scope
        .repositories
        .iter()
        .map(|listed| {
            if Some(listed.repository.id) == own {
                scope.root.clone()
            } else {
                scope.root.join(&listed.repository.path)
            }
        })
        .collect();
    Ok(Place {
        root: scope.root,
        repositories,
    })
}

fn assemble(model: &ModelRef, place: &Place, instructions: &Instructions) -> String {
    let sections = [
        Some(BASE.trim_end().to_owned()),
        Some(model_section(model)),
        Some(checkout_section(place)),
        rules_section(&place.root, instructions),
        Some(format!("## Environment\n\n{ENVIRONMENT}")),
    ];
    sections
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn model_section(model: &ModelRef) -> String {
    format!(
        "## Model\n\nThis turn runs on the model `{}` from the provider `{}`.",
        model.model_id, model.provider_id
    )
}

fn checkout_section(place: &Place) -> String {
    let root = &place.root;
    let repositories: Vec<_> = place
        .repositories
        .iter()
        .map(|dir| format!("- `{}`", relative(root, dir).display()))
        .collect();
    let listing = if repositories.is_empty() {
        "There is no git repository in the checkout.".to_owned()
    } else {
        format!(
            "The git repositories in the checkout are:\n{}",
            repositories.join("\n")
        )
    };
    format!(
        "## Checkout\n\nYou work in the checkout at `{}`. Relative paths are relative to it.\n\n\
         {listing}",
        root.display()
    )
}

/// As regras pessoais e depois as do projeto, ou nada quando não há nenhuma.
fn rules_section(root: &Path, instructions: &Instructions) -> Option<String> {
    let personal = instructions
        .personal
        .iter()
        .map(|instruction| tagged("personal", &instruction.path, instruction));
    let project = instructions
        .project
        .iter()
        .map(|instruction| tagged("project", relative(root, &instruction.path), instruction));
    let files: Vec<_> = personal.chain(project).collect();
    if files.is_empty() {
        return None;
    }
    Some(format!(
        "## Rules\n\n{RULES_INTRO}\n\n{}",
        files.join("\n\n")
    ))
}

fn tagged(scope: &str, path: &Path, instruction: &Instruction) -> String {
    format!(
        "<instructions scope=\"{scope}\" path=\"{}\">\n{}\n</instructions>",
        path.display(),
        instruction.text
    )
}

/// O caminho relativo à raiz, `.` para a própria raiz.
fn relative<'a>(root: &Path, path: &'a Path) -> &'a Path {
    let inside = path.strip_prefix(root).unwrap_or(path);
    if inside.as_os_str().is_empty() {
        Path::new(".")
    } else {
        inside
    }
}
