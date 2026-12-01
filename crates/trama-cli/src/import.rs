//! O `trama import delta --dry-run` (#191): a prévia da importação do histórico do Delta, sem
//! gravar nada no Trama. A gravação vem no #192.
//!
//! A cópia, o sandbox e a leitura ficam no `trama_runtime::delta_import`; o CLI só lê as settings
//! da instância e mostra o relatório, em texto ou, com `--json`, uma linha por thread e uma com os
//! totais.

use std::fmt::Write as _;
use std::io::{self, Write};

use trama_runtime::delta_import::formats::Harness;
use trama_runtime::delta_import::{
    self, DeltaImportError, DeltaImportSettings, LEFT_OUT, Outcome, Report, ReportEntry,
    ThreadPreview,
};
use trama_runtime::{CancellationToken, Instance};

use crate::args::{DeltaImportArgs, ImportArgs, ImportCommand};
use crate::extensions;
use crate::interrupts::Interrupts;
use crate::output;

/// Roda o comando e devolve o código de saída do processo.
pub async fn run(args: ImportArgs) -> u8 {
    let ImportCommand::Delta(args) = args.command;
    delta(args).await
}

async fn delta(args: DeltaImportArgs) -> u8 {
    if !args.dry_run {
        let _ = writeln!(
            io::stderr(),
            "erro: por enquanto o `trama import delta` só mostra a prévia: rode com --dry-run; a \
             gravação no Trama vem no #192"
        );
        return output::USAGE;
    }
    let mut interrupts = match Interrupts::listen() {
        Ok(interrupts) => interrupts,
        Err(error) => {
            let _ = writeln!(io::stderr(), "erro: não foi possível ouvir Ctrl-C: {error}");
            return output::FAILED;
        }
    };
    let cancel = CancellationToken::new();
    let preview_cancel = cancel.clone();
    let mut task = tokio::task::spawn_blocking(move || preview(&preview_cancel));
    let report = tokio::select! {
        report = &mut task => report,
        () = interrupts.next() => {
            cancel.cancel();
            task.await
        }
    };
    match report {
        Ok(Ok(report)) => {
            extensions::print(&if args.json {
                json(&report)
            } else {
                text(&report)
            });
            output::COMPLETED
        }
        Ok(Err(error)) => {
            let _ = writeln!(io::stderr(), "erro: {error}");
            output::FAILED
        }
        Err(error) => {
            let _ = writeln!(io::stderr(), "erro: a prévia do Delta falhou: {error}");
            output::FAILED
        }
    }
}

/// O erro da prévia: o da instância ou o da importação.
#[derive(Debug, thiserror::Error)]
enum PreviewError {
    #[error(transparent)]
    Instance(#[from] trama_runtime::RuntimeError),
    #[error(transparent)]
    Import(#[from] DeltaImportError),
}

/// A prévia com as settings da instância.
fn preview(cancel: &CancellationToken) -> Result<Report, PreviewError> {
    let settings = DeltaImportSettings::load(&Instance::from_env()?)?;
    Ok(delta_import::dry_run(&settings, cancel)?)
}

/// O relatório em JSON, uma linha por thread e uma com os totais.
fn json(report: &Report) -> String {
    let mut out = String::new();
    for line in report.json_lines() {
        let _ = writeln!(out, "{line}");
    }
    out
}

/// O relatório em texto.
fn text(report: &Report) -> String {
    let totals = report.totals();
    let mut out = String::from("Prévia da importação do Delta: nada foi gravado no Trama.\n");
    let _ = writeln!(
        out,
        "\nEntraria no Trama: {}, com {}.",
        count(totals.import, "thread", "threads"),
        count(totals.messages, "mensagem", "mensagens")
    );
    for entry in &report.entries {
        if let Outcome::Import(preview) = &entry.outcome {
            let _ = writeln!(out, "  {}\n    {}", heading(entry), details(preview));
        }
    }
    let _ = writeln!(
        out,
        "\nFica de fora: {}.",
        count(totals.skip, "thread", "threads")
    );
    for entry in &report.entries {
        if let Outcome::Skip(reason) = &entry.outcome {
            let _ = writeln!(out, "  {}\n    {}", heading(entry), reason.describe());
        }
    }
    out.push_str("\nO import não traz:\n");
    for left in LEFT_OUT {
        let _ = writeln!(out, "  - {}: {}", left.what, left.why);
    }
    out
}

/// O id e o título da thread, com a marca de arquivada.
fn heading(entry: &ReportEntry) -> String {
    let archived = if entry.archived { " (arquivada)" } else { "" };
    format!("{}  {}{archived}", entry.id, entry.title)
}

/// O que entraria de uma thread, numa linha.
fn details(preview: &ThreadPreview) -> String {
    let mut parts = vec![count(preview.messages, "mensagem", "mensagens")];
    parts.push(match &preview.harness {
        Harness::Delta => "Delta".to_owned(),
        Harness::Acp { agent_id } => format!("ACP {}", agent_id.as_deref().unwrap_or("?")),
    });
    if let Some(model) = &preview.model {
        parts.push(format!("{}/{}", model.provider, model.model));
    }
    if preview.images > 0 {
        parts.push(count(preview.images, "imagem", "imagens"));
    }
    if preview.comments > 0 {
        parts.push(count(preview.comments, "comentário", "comentários"));
    }
    if let Some(parent) = &preview.parent {
        let kind = if preview.agent_spawned {
            "subagente"
        } else {
            "fork"
        };
        parts.push(format!("{kind} de {parent}"));
    }
    parts.join(" · ")
}

/// O número com a palavra no singular ou no plural.
fn count(number: usize, singular: &str, plural: &str) -> String {
    format!("{number} {}", if number == 1 { singular } else { plural })
}
