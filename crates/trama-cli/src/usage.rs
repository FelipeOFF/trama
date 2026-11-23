//! O `trama usage`: o uso dos modelos nos últimos dias, com o custo calculado na leitura, o uso
//! por thread e o de uma thread, com o custo que o agente ACP informou, e o `trama usage clear`,
//! que apaga o registro (J22, J23, J43, J44).

use std::fmt::Write as _;
use std::io::{self, Write};

use serde_json::{Value, json};
use trama_runtime::{
    Cost, CostQuality, Instance, Runtime, RuntimeError, UsageGrouping, UsageReport, UsageTotals,
};

use crate::args::{UsageArgs, UsageBy, UsageCommand};
use crate::extensions;
use crate::output;

/// Roda o comando e devolve o código de saída do processo.
pub async fn run(args: UsageArgs) -> u8 {
    match execute(args).await {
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

async fn execute(args: UsageArgs) -> Result<String, RuntimeError> {
    let runtime = Runtime::open(Instance::from_env()?).await?;
    if matches!(args.command, Some(UsageCommand::Clear)) {
        runtime.clear_usage().await?;
        let report = runtime.usage_report(1, UsageGrouping::Model).await?;
        return Ok(format!(
            "uso apagado; registrado desde {}\n",
            report.recorded_since
        ));
    }
    let report = if let Some(thread) = args.thread {
        runtime.thread_usage_report(thread, args.days).await?
    } else {
        let by = match args.by {
            UsageBy::Day => UsageGrouping::Day,
            UsageBy::Model => UsageGrouping::Model,
            UsageBy::Provider => UsageGrouping::Provider,
            UsageBy::Purpose => UsageGrouping::Purpose,
            UsageBy::Thread => UsageGrouping::Thread,
        };
        runtime
            .usage_report(args.days.unwrap_or(DEFAULT_DAYS), by)
            .await?
    };
    Ok(if args.json {
        format!("{}\n", report_json(&report))
    } else {
        report_text(&report)
    })
}

/// Os dias do período sem `--days`.
const DEFAULT_DAYS: u32 = 30;

/// O nome da qualidade no texto.
const fn quality_name(quality: CostQuality) -> &'static str {
    match quality {
        CostQuality::Calculated => "calculado",
        CostQuality::Estimate => "equivalente em API, estimativa",
        CostQuality::SettingsPrice => "preço das settings",
        CostQuality::AgentReported => "informado pelo agente",
    }
}

fn plural(count: u64, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

fn cost_text(cost: &Cost) -> String {
    let qualities: Vec<&str> = cost.qualities.iter().map(|q| quality_name(*q)).collect();
    format!(
        "{:.6} {} ({})",
        cost.amount,
        cost.currency,
        qualities.join("; ")
    )
}

/// Os números de um grupo ou do total, numa linha.
fn totals_text(totals: &UsageTotals) -> String {
    let usage = &totals.usage;
    let mut costs: Vec<String> = totals.costs.iter().map(cost_text).collect();
    if totals.unpriced_requests > 0 {
        costs.push(if costs.is_empty() {
            "sem preço".to_owned()
        } else {
            format!(
                "{} sem preço",
                plural(totals.unpriced_requests, "request", "requests")
            )
        });
    }
    format!(
        "{}, entrada {}, saída {}, cache lido {}, cache gravado {}, custo {}",
        plural(totals.requests, "request", "requests"),
        usage.input,
        usage.output,
        usage.cache_read,
        usage.cache_write,
        costs.join(" + ")
    )
}

fn report_text(report: &UsageReport) -> String {
    let mut text = String::new();
    if let Some(thread) = report.thread {
        let _ = writeln!(text, "thread {thread}");
    }
    let _ = writeln!(text, "registrado desde {}", report.recorded_since);
    if report.total.requests > 0 || !report.total.costs.is_empty() {
        totals_section(&mut text, report);
    }
    gaps_text(&mut text, report);
    text
}

fn totals_section(text: &mut String, report: &UsageReport) {
    let _ = write!(
        text,
        "período: {} a {}, {}",
        report.first_day,
        report.last_day,
        plural(u64::from(report.days), "dia", "dias")
    );
    if report.incomplete {
        let _ = write!(
            text,
            ", incompleto: começa antes de {}",
            report.recorded_since
        );
    }
    text.push('\n');
    for group in &report.groups {
        let providers = if group.model_providers.is_empty() {
            String::new()
        } else {
            format!(" ({})", group.model_providers.join(", "))
        };
        let _ = writeln!(
            text,
            "{}{providers}: {}",
            group.key,
            totals_text(&group.totals)
        );
    }
    let total = &report.total;
    let _ = writeln!(text, "total: {}", totals_text(total));
    let _ = writeln!(
        text,
        "{} com a faixa aproximada",
        plural(total.approximate_tier_requests, "request", "requests")
    );
    let _ = writeln!(
        text,
        "{} sem preço",
        plural(total.unpriced_requests, "request", "requests")
    );
}

/// As linhas do uso que ficou fora do registro no período.
fn gaps_text(text: &mut String, report: &UsageReport) {
    if report.gaps.acp_turns > 0 {
        let _ = writeln!(
            text,
            "{} sem uso",
            plural(report.gaps.acp_turns, "turno ACP", "turnos ACP")
        );
    }
    if report.gaps.jev_compactions > 0 {
        let _ = writeln!(
            text,
            "{} sem uso",
            plural(
                report.gaps.jev_compactions,
                "compactação pelo Jev",
                "compactações pelo Jev"
            )
        );
    }
}

fn totals_json(totals: &UsageTotals) -> Value {
    let usage = &totals.usage;
    let split = usage.cache_write_split.unwrap_or_default();
    let costs: Vec<Value> = totals
        .costs
        .iter()
        .map(|cost| {
            let qualities: Vec<&str> = cost.qualities.iter().map(|q| q.as_str()).collect();
            json!({ "currency": cost.currency, "amount": cost.amount, "quality": qualities })
        })
        .collect();
    json!({
        "requests": totals.requests,
        "input_tokens": usage.input,
        "output_tokens": usage.output,
        "cache_read_tokens": usage.cache_read,
        "cache_write_tokens": usage.cache_write,
        "cache_write_5m_tokens": split.five_minutes,
        "cache_write_1h_tokens": split.one_hour,
        "cost": costs,
        "unpriced_requests": totals.unpriced_requests,
        "approximate_tier_requests": totals.approximate_tier_requests,
    })
}

fn report_json(report: &UsageReport) -> Value {
    let groups: Vec<Value> = report
        .groups
        .iter()
        .map(|group| {
            let mut value = totals_json(&group.totals);
            value["key"] = json!(group.key);
            if report.by == UsageGrouping::Provider {
                value["model_providers"] = json!(group.model_providers);
            }
            if let Some(thread) = group.thread {
                value["thread_id"] = json!(thread.to_string());
            }
            if let (Some(model), Some(purpose)) = (&group.model, group.purpose) {
                value["model"] = json!(model);
                value["purpose"] = json!(purpose.as_str());
            }
            value
        })
        .collect();
    let mut shown = json!({
        "by": report.by.as_str(),
        "period": {
            "days": report.days,
            "first_day": report.first_day,
            "last_day": report.last_day,
            "incomplete": report.incomplete,
        },
        "tracking_since": report.tracking_since.as_millis(),
        "recorded_since": report.recorded_since,
        "groups": groups,
        "total": totals_json(&report.total),
        "approximate_tier_requests": report.total.approximate_tier_requests,
        "unpriced_requests": report.total.unpriced_requests,
        "jev_compactions_without_usage": report.gaps.jev_compactions,
        "acp_turns_without_usage": report.gaps.acp_turns,
    });
    if let Some(thread) = report.thread {
        shown["thread_id"] = json!(thread.to_string());
    }
    shown
}
