//! O checkout isolado pelo CLI (#129, K11, K13, K14 e K19): `trama thread isolate`, `merge`,
//! `archive`, `unarchive` (L53) e `delete`, e `trama checkout list` e `prune`.
//!
//! O resultado vai ao stdout, e os avisos, ao stderr, numa linha cada, como os do `trama run`.

use std::fmt::Write as _;
use std::io::{self, Write};

use jiff::tz::TimeZone;
use serde_json::{Value, json};
use trama_core::Timestamp;
use trama_runtime::ipc::{
    Client,
    wire::{ThreadOperation, ThreadOperationResult},
};
use trama_runtime::{CheckoutListing, Instance, PieceLabel, Pruned, Runtime, RuntimeError};

use crate::args::{CheckoutArgs, CheckoutCommand, ThreadCommand};
use crate::output;

/// Os comandos de thread que mexem no checkout isolado.
pub async fn thread(command: ThreadCommand) -> u8 {
    let mut err = io::stderr();
    match thread_execute(command, &mut err).await {
        Ok((shown, status)) => {
            let _ = io::stdout().write_all(shown.as_bytes());
            status
        }
        Err(error) => {
            let _ = writeln!(err, "erro: {error}");
            if matches!(
                error,
                RuntimeError::UnmergedWork { .. } | RuntimeError::IsolationRefused { .. }
            ) || error.is_usage()
            {
                output::USAGE
            } else {
                output::FAILED
            }
        }
    }
}

async fn thread_execute(
    command: ThreadCommand,
    err: &mut impl Write,
) -> Result<(String, u8), RuntimeError> {
    let mut shown = String::new();
    let status = match command {
        ThreadCommand::Isolate { thread } => {
            let runtime = Runtime::open(Instance::from_env()?).await?;
            let isolated = runtime.isolate_thread(thread).await?;
            notices(err, &isolated.notices);
            isolated.isolation.map_or(output::FAILED, |isolation| {
                let _ = writeln!(shown, "{}", isolation.root.display());
                output::COMPLETED
            })
        }
        ThreadCommand::Merge { thread } => {
            let runtime = Runtime::open(Instance::from_env()?).await?;
            let report = runtime.merge_thread(thread).await?;
            for line in report.lines() {
                let _ = writeln!(shown, "{line}");
            }
            if report.incomplete() {
                output::FAILED
            } else {
                output::COMPLETED
            }
        }
        ThreadCommand::List { .. } | ThreadCommand::Show { .. } => output::USAGE,
        other => lifecycle(other, err, &mut shown).await?,
    };
    Ok((shown, status))
}

/// Runs the command on the open app or a local runtime and formats its result.
async fn lifecycle(
    command: ThreadCommand,
    err: &mut impl Write,
    shown: &mut String,
) -> Result<u8, RuntimeError> {
    let (thread, operation) = match command {
        ThreadCommand::Archive { thread } => (thread, ThreadOperation::Archive { thread }),
        ThreadCommand::Unarchive { thread } => (thread, ThreadOperation::Unarchive { thread }),
        ThreadCommand::Delete { thread, discard } => {
            (thread, ThreadOperation::Delete { thread, discard })
        }
        ThreadCommand::Rename { thread, title } => {
            (thread, ThreadOperation::Rename { thread, title })
        }
        ThreadCommand::Tags { thread } => (thread, ThreadOperation::Tags { thread }),
        ThreadCommand::Fork { thread, through } => {
            (thread, ThreadOperation::Fork { thread, through })
        }
        _ => return Ok(output::USAGE),
    };
    let instance = Instance::from_env()?;
    let result = if let Some(client) = Client::connect(&instance).await {
        client.thread_operation(operation).await?
    } else {
        Runtime::open(instance)
            .await?
            .thread_operation(operation)
            .await?
    };
    show_operation(result, thread, err, shown);
    Ok(output::COMPLETED)
}

fn show_operation(
    result: ThreadOperationResult,
    thread: trama_core::ThreadId,
    err: &mut impl Write,
    shown: &mut String,
) {
    match result {
        ThreadOperationResult::Archived(warnings) => {
            notices(err, &warnings);
            let _ = writeln!(shown, "thread arquivada: {thread}");
        }
        ThreadOperationResult::Unarchived(warnings) => {
            notices(err, &warnings);
            let _ = writeln!(shown, "thread unarchived: {thread}");
        }
        ThreadOperationResult::Deleted => {
            let _ = writeln!(shown, "thread apagada: {thread}");
        }
        ThreadOperationResult::Renamed => {
            let _ = writeln!(shown, "thread renomeada: {thread}");
        }
        ThreadOperationResult::Tags(tags) => {
            for tag in tags {
                let _ = writeln!(shown, "{}  {}", tag.id, tag.name);
            }
        }
        ThreadOperationResult::Forked(fork) => {
            let _ = writeln!(shown, "{fork}");
        }
    }
}

fn notices(err: &mut impl Write, notices: &[String]) {
    for notice in notices {
        let _ = writeln!(err, "· {notice}");
    }
}

/// O `trama checkout`.
pub async fn checkout(args: CheckoutArgs) -> u8 {
    match checkout_execute(args.command).await {
        Ok(shown) => {
            let _ = io::stdout().write_all(shown.as_bytes());
            output::COMPLETED
        }
        Err(error) => {
            let _ = writeln!(io::stderr(), "erro: {error}");
            output::FAILED
        }
    }
}

async fn checkout_execute(command: CheckoutCommand) -> Result<String, RuntimeError> {
    let runtime = Runtime::open(Instance::from_env()?).await?;
    match command {
        CheckoutCommand::List { json } => {
            let listed = runtime.isolated_checkouts().await?;
            Ok(if json {
                format!("{}\n", list_json(&listed))
            } else {
                list_text(&listed)
            })
        }
        CheckoutCommand::Prune { discard } => {
            let pruned = runtime.prune_checkouts(discard).await?;
            Ok(prune_text(&pruned, discard))
        }
    }
}

/// Um checkout isolado por bloco: a thread, a pasta, as branches, o tamanho, o último turno e o
/// que falta mesclar.
fn list_text(listed: &[CheckoutListing]) -> String {
    if listed.is_empty() {
        return "nenhum checkout isolado\n".to_owned();
    }
    let mut text = String::new();
    for listing in listed {
        let title = listing.title.as_deref().unwrap_or("sem título");
        let archived = if listing.archived { "  arquivada" } else { "" };
        let _ = writeln!(text, "{}  {title}{archived}", listing.thread);
        let _ = writeln!(text, "  pasta: {}", listing.root.display());
        for (label, branch) in &listing.branches {
            let place = PieceLabel::of(label);
            let _ = writeln!(text, "  branch: {place} → {branch}");
        }
        let last = listing
            .last_turn
            .map_or_else(|| "nenhum".to_owned(), local_time);
        let _ = writeln!(
            text,
            "  tamanho: {} · último turno: {last}",
            size(listing.size)
        );
        if listing.unmerged.is_empty() {
            let _ = writeln!(text, "  falta mesclar: nada");
        } else {
            for line in &listing.unmerged.lines() {
                let _ = writeln!(text, "  falta mesclar: {line}");
            }
        }
    }
    text
}

fn list_json(listed: &[CheckoutListing]) -> Value {
    listed
        .iter()
        .map(|listing| {
            json!({
                "thread": listing.thread.to_string(),
                "title": listing.title,
                "archived": listing.archived,
                "root": listing.root.display().to_string(),
                "branches": listing.branches.iter().map(|(label, branch)| json!({
                    "path": PieceLabel::of(label).to_string(),
                    "branch": branch,
                })).collect::<Vec<_>>(),
                "size_bytes": listing.size,
                "last_turn": listing.last_turn.map(Timestamp::as_millis),
                "unmerged": listing.unmerged.lines(),
            })
        })
        .collect()
}

/// O que o `prune` apagou e o que ficou, com o motivo.
fn prune_text(pruned: &[Pruned], discard: bool) -> String {
    if pruned.is_empty() {
        return "nenhum checkout isolado fora de uso\n".to_owned();
    }
    let mut text = String::new();
    for found in pruned {
        if found.removed {
            let _ = writeln!(
                text,
                "apagado: {} ({}, thread {})",
                found.root.display(),
                found.reason,
                found.thread
            );
            if discard {
                for line in &found.unmerged.lines() {
                    let _ = writeln!(text, "  descartado: {line}");
                }
            }
        } else {
            let _ = writeln!(
                text,
                "ficou: {} ({}, thread {}): tem trabalho não mesclado; mescle com `trama thread \
                 merge` ou apague com --discard",
                found.root.display(),
                found.reason,
                found.thread
            );
            for line in &found.unmerged.lines() {
                let _ = writeln!(text, "  falta mesclar: {line}");
            }
        }
    }
    text
}

/// O tamanho em bytes, KiB, MiB ou GiB.
fn size(bytes: u64) -> String {
    const UNITS: [&str; 3] = ["KiB", "MiB", "GiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    #[allow(
        clippy::cast_precision_loss,
        reason = "O tamanho aparece com uma casa decimal."
    )]
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// O horário no fuso do sistema.
fn local_time(at: Timestamp) -> String {
    jiff::Timestamp::from_millisecond(at.as_millis()).map_or_else(
        |_| at.as_millis().to_string(),
        |time| {
            time.to_zoned(TimeZone::system())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        },
    )
}

#[cfg(test)]
#[path = "isolation_tests.rs"]
mod tests;
