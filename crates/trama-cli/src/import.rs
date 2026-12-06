//! O `trama import delta`: grava no Trama as threads do Delta, do motor dele (#192) e dos agentes
//! ACP (#194), ou, com `--dry-run`, só mostra a prévia, sem gravar nada (#191).
//!
//! A cópia, o sandbox, a leitura e a gravação ficam no `trama_runtime::delta_import`; o CLI lê as
//! settings da instância, abre o workspace do diretório atual, onde as threads novas entram, e
//! mostra o relatório, em texto ou, com `--json`, uma linha por thread e uma com os totais.

use std::fmt::Write as _;
use std::io::{self, Write};

use trama_runtime::delta_import::formats::Harness;
use trama_runtime::delta_import::{
    self, AgentMap, DeltaImportError, DeltaImportSettings, Export, ImportEntry, ImportReport,
    ImportStatus, LEFT_OUT, Outcome, Report, ReportEntry, TAG, Target, ThreadPreview,
};
use trama_runtime::{CancellationToken, Instance, Runtime, RuntimeError};

use crate::args::{DeltaImportArgs, ImportArgs, ImportCommand};
use crate::extensions::{self, CurrentDirError};
use crate::interrupts::Interrupts;
use crate::output;

/// Roda o comando e devolve o código de saída do processo.
pub async fn run(args: ImportArgs) -> u8 {
    let ImportCommand::Delta(args) = args.command;
    delta(args).await
}

/// O erro do comando: o da instância, o da importação ou o do diretório atual.
#[derive(Debug, thiserror::Error)]
enum ImportError {
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error(transparent)]
    Import(#[from] DeltaImportError),
    #[error(transparent)]
    CurrentDir(#[from] CurrentDirError),
    #[error("a leitura do Delta parou: {0}")]
    Task(String),
}

async fn delta(args: DeltaImportArgs) -> u8 {
    let mut interrupts = match Interrupts::listen() {
        Ok(interrupts) => interrupts,
        Err(error) => {
            let _ = writeln!(io::stderr(), "erro: não foi possível ouvir Ctrl-C: {error}");
            return output::FAILED;
        }
    };
    let cancel = CancellationToken::new();
    let mut task = Box::pin(import(args, &cancel));
    let shown = tokio::select! {
        biased;
        () = interrupts.next() => {
            cancel.cancel();
            task.await
        }
        shown = &mut task => shown,
    };
    match shown {
        Ok(shown) => {
            extensions::print(&shown);
            output::COMPLETED
        }
        Err(error) => {
            let _ = writeln!(io::stderr(), "erro: {error}");
            output::FAILED
        }
    }
}

async fn import(args: DeltaImportArgs, cancel: &CancellationToken) -> Result<String, ImportError> {
    let (exported, agents) = read(cancel).await?;
    if cancel.is_cancelled() {
        return Err(DeltaImportError::Cancelled.into());
    }
    if args.dry_run {
        return Ok(preview(&Report::with_agents(&exported, &agents), args.json));
    }
    write(&exported, args.json, cancel).await
}

/// Lê as threads de uma cópia dos dados do Delta, com as settings da instância, e os agentes ACP
/// que elas declaram, para a prévia.
async fn read(cancel: &CancellationToken) -> Result<(Export, AgentMap), ImportError> {
    let reading = cancel.clone();
    tokio::task::spawn_blocking(move || {
        let instance = Instance::from_env()?;
        let settings = DeltaImportSettings::load(&instance)?;
        let agents = AgentMap::load(&instance)?;
        Ok::<_, ImportError>((delta_import::read_copy(&settings, &reading)?, agents))
    })
    .await
    .map_err(|error| ImportError::Task(error.to_string()))?
}

/// Grava as threads no workspace do diretório atual e devolve o relatório.
async fn write(
    exported: &Export,
    json: bool,
    cancel: &CancellationToken,
) -> Result<String, ImportError> {
    let runtime = Runtime::open(Instance::from_env()?).await?;
    let dir = extensions::current_dir()?;
    let opened = runtime.open_workspace(&dir).await?;
    let member = opened.opened.checkout.id;
    let target = match opened.virtual_root {
        Some(root) => Target {
            checkout: root,
            primary: Some(member),
        },
        None => Target {
            checkout: member,
            primary: None,
        },
    };
    let report = delta_import::import(&runtime, exported, target, cancel).await?;
    Ok(if json {
        lines(report.json_lines())
    } else {
        imported(&report, &opened.opened.checkout.root)
    })
}

/// As linhas JSON, uma por linha.
fn lines(lines: Vec<serde_json::Value>) -> String {
    let mut out = String::new();
    for line in lines {
        let _ = writeln!(out, "{line}");
    }
    out
}

/// As linhas de uma thread no relatório da gravação em texto.
fn imported_entry(out: &mut String, entry: &ImportEntry) {
    let archived = if entry.archived { " (arquivada)" } else { "" };
    let _ = writeln!(out, "  {}  {}{archived}", entry.id, entry.title);
    let detail = match &entry.status {
        ImportStatus::Imported(imported) | ImportStatus::Updated(imported) => {
            let mut parts = vec![
                count(imported.turns, "turno novo", "turnos novos"),
                count(imported.segments, "segmento", "segmentos"),
            ];
            if imported.images > 0 {
                parts.push(count(imported.images, "imagem", "imagens"));
            }
            if imported.comments > 0 {
                parts.push(count(imported.comments, "comentário", "comentários"));
            }
            format!("{} no Trama: {}", imported.thread, parts.join(", "))
        }
        ImportStatus::Unchanged(thread) => format!("{thread} no Trama"),
        ImportStatus::Skipped(skipped) => skipped.describe(),
    };
    let _ = writeln!(out, "    {detail}");
    if let Some(agent) = &entry.agent {
        let _ = writeln!(out, "    {}", agent.describe());
    }
    if let (Some(parent), Some(link)) = (&entry.parent, entry.link) {
        let state = if link.new {
            "ligada agora"
        } else {
            "já ligada"
        };
        let _ = writeln!(
            out,
            "    {} de {} no Trama ({state})",
            parent.kind(),
            parent.id
        );
    }
    if !entry.left_out.is_empty() {
        let _ = writeln!(out, "    fica de fora: {}", entry.left_out.describe());
    }
}

/// O relatório da gravação em texto.
fn imported(report: &ImportReport, root: &std::path::Path) -> String {
    let totals = report.totals();
    let mut out = format!(
        "Importação do Delta: {} importadas, {} atualizadas, {} sem mudança e {} puladas.\n",
        totals.imported, totals.updated, totals.unchanged, totals.skipped
    );
    let _ = writeln!(
        out,
        "As threads novas entraram no workspace de {}, com a tag \"{TAG}\".",
        root.display()
    );
    let sections = ["Importadas", "Atualizadas", "Sem mudança", "Puladas"];
    for (index, name) in sections.into_iter().enumerate() {
        let entries: Vec<_> = report
            .entries
            .iter()
            .filter(|entry| section(&entry.status) == index)
            .collect();
        if entries.is_empty() {
            continue;
        }
        let _ = writeln!(out, "\n{name}:");
        for entry in entries {
            imported_entry(&mut out, entry);
        }
    }
    if totals.linked > 0 {
        let _ = writeln!(
            out,
            "\n{}.",
            count(
                totals.linked,
                "filha ligada à mãe nesta importação",
                "filhas ligadas às mães nesta importação"
            )
        );
    }
    if let Some(error) = &report.images_error {
        let _ = writeln!(out, "\nAs imagens ficaram de fora: {error}");
    }
    not_imported(&mut out);
    out
}

/// A seção do relatório em texto em que a thread aparece, na ordem das seções.
const fn section(status: &ImportStatus) -> usize {
    match status {
        ImportStatus::Imported(_) => 0,
        ImportStatus::Updated(_) => 1,
        ImportStatus::Unchanged(_) => 2,
        ImportStatus::Skipped(_) => 3,
    }
}

/// O que o import não traz, no fim do relatório em texto.
fn not_imported(out: &mut String) {
    out.push_str("\nO import não traz:\n");
    for left in LEFT_OUT {
        let _ = writeln!(out, "  - {}: {}", left.what, left.why);
    }
}

/// O relatório da prévia: em JSON, uma linha por thread e uma com os totais; senão, em texto.
fn preview(report: &Report, json: bool) -> String {
    if json {
        return lines(report.json_lines());
    }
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
            if let Some(agent) = &preview.agent {
                let _ = writeln!(out, "    {}", agent.describe());
            }
            if !preview.left_out.is_empty() {
                let _ = writeln!(out, "    fica de fora: {}", preview.left_out.describe());
            }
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
    if let Some(error) = &report.images_error {
        let _ = writeln!(out, "\nAs imagens ficaram de fora: {error}");
    }
    not_imported(&mut out);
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
