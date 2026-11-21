//! O `trama hooks list`: os hooks que um turno no diretório atual rodaria, com o evento, o
//! matcher, o tipo e a origem de cada um, e o que ficou de fora deles (I44). Só lê.

use std::fmt::Write as _;
use std::io::{self, Write};

use serde_json::{Value, json};
use trama_runtime::{HookList, HookOrigin, Instance, Runtime, RuntimeError, SourcedHook};

use crate::args::{HooksArgs, HooksCommand};
use crate::output;

/// Por que o `trama hooks list` não listou os hooks.
#[derive(Debug, thiserror::Error)]
enum HooksError {
    #[error("não foi possível ler o diretório atual: {0}")]
    CurrentDir(io::Error),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

/// Roda o comando e devolve o código de saída do processo.
pub async fn run(args: HooksArgs) -> u8 {
    let HooksCommand::List { json } = args.command;
    match list().await {
        Ok(list) => {
            let mut err = io::stderr().lock();
            if list.disabled {
                let place = list
                    .disabled_in
                    .as_ref()
                    .map(|file| format!(" em {}", file.display()))
                    .unwrap_or_default();
                let _ = writeln!(
                    err,
                    "aviso: o `disableAllHooks`{place} desliga todos os hooks"
                );
            }
            for problem in &list.problems {
                let _ = writeln!(err, "aviso: {problem}");
            }
            let shown = if json {
                format!("{}\n", list_json(&list))
            } else {
                list_text(&list)
            };
            let mut out = io::stdout().lock();
            // Um stdout fechado, como num pipe, não muda o desfecho.
            let _ = out.write_all(shown.as_bytes());
            let _ = out.flush();
            output::COMPLETED
        }
        Err(error) => {
            let _ = writeln!(io::stderr(), "erro: {error}");
            output::FAILED
        }
    }
}

async fn list() -> Result<HookList, HooksError> {
    let runtime = Runtime::open(Instance::from_env()?).await?;
    let dir = std::env::current_dir().map_err(HooksError::CurrentDir)?;
    Ok(runtime.hooks(dir).await?)
}

/// Uma linha por hook: o evento, o matcher, o tipo, com o comando de um `command` ou a URL de um
/// `http`, a origem e o arquivo, e de que hook ele é cópia, quando é.
fn list_text(list: &HookList) -> String {
    let mut text = String::new();
    for (index, sourced) in list.catalog.sourced().iter().enumerate() {
        let hook = &sourced.hook;
        let _ = write!(
            text,
            "{}\t{}\t{}\t{}\t{}",
            hook.event,
            hook.matcher,
            kind(sourced),
            origin_name(&sourced.origin),
            sourced.origin.file().display()
        );
        if let Some(original) = list.catalog.original(index) {
            let _ = write!(
                text,
                "\t(igual ao {}: roda uma vez)",
                of_origin(&original.origin)
            );
        }
        text.push('\n');
    }
    text
}

/// O tipo do hook, com o comando de um `command` e a URL de um `http`.
fn kind(sourced: &SourcedHook) -> String {
    let handler = &sourced.hook.handler;
    match handler.kind() {
        kind @ ("command" | "http") => format!("{kind} `{}`", handler.label()),
        other => other.to_owned(),
    }
}

/// A fonte do hook, como a pessoa a chama.
const fn origin_name(origin: &HookOrigin) -> &'static str {
    match origin {
        HookOrigin::Instance(_) => "instância",
        HookOrigin::Workspace(_) => "workspace",
        HookOrigin::ClaudeUser(_) => "usuário do Claude Code",
        HookOrigin::ClaudeProject(_) => "projeto do Claude Code",
        HookOrigin::ClaudeLocal(_) => "local do Claude Code",
        HookOrigin::Plugin { .. } => "plugin",
        HookOrigin::Skill { .. } => "frontmatter da skill",
    }
}

/// A fonte depois de "igual ao": "da instância", "do workspace" ou "do usuário do Claude Code".
fn of_origin(origin: &HookOrigin) -> String {
    let article = if matches!(origin, HookOrigin::Instance(_)) {
        "da"
    } else {
        "do"
    };
    format!("{article} {}", origin_name(origin))
}

fn list_json(list: &HookList) -> Value {
    Value::Array(
        list.catalog
            .sourced()
            .iter()
            .enumerate()
            .map(|(index, sourced)| {
                let repeats = list.catalog.original(index).map(|original| {
                    json!({
                        "origin": original.origin.as_str(),
                        "file": original.origin.file().display().to_string(),
                    })
                });
                json!({
                    "event": sourced.hook.event.as_str(),
                    "matcher": sourced.hook.matcher.to_string(),
                    "type": sourced.hook.handler.kind(),
                    "hook": sourced.hook.handler.label(),
                    "origin": sourced.origin.as_str(),
                    "file": sourced.origin.file().display().to_string(),
                    "repeats": repeats,
                })
            })
            .collect(),
    )
}
