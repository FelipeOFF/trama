//! O relatório do uso (J22, J23, J43, J44, J45): a tabela diária dos últimos dias, agrupada, com o
//! custo calculado na leitura pelo preço que vale em cada dia, e as linhas de qualidade. A visão
//! por thread sai dos registros por request e do custo que os agentes informaram nos turnos; o
//! total oficial sai da tabela diária. O custo que um agente informou vence o preço.

use std::collections::{BTreeMap, BTreeSet};

use trama_core::{CacheWriteSplit, Purpose, ThreadId, Timestamp, TokenUsage};
use trama_db::{DailyUsage, ThreadUsage};
use trama_llm::pricing::{Rates, canonical_model};

use crate::RuntimeError;
use crate::agents;
use crate::pricing::lookup;
use crate::runtime::Runtime;
use crate::settings::Settings;
use crate::usage::{RETENTION_SETTING, UsageGaps, first_kept_day, local_day};

/// Os providers de acesso por assinatura, em que o custo é o equivalente em API (J22).
const SUBSCRIPTIONS: [&str; 4] = ["chatgpt", "copilot", "grok", "opencode-go"];

/// Como o relatório agrupa as linhas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageGrouping {
    /// Pelo dia local.
    Day,
    /// Pelo modelo do vendor, como `anthropic/claude-opus-5-5`.
    Model,
    /// Pelo provider de acesso.
    Provider,
    /// Pelo propósito do request.
    Purpose,
    /// Pela thread, a partir dos registros por request e do custo dos turnos de agente.
    Thread,
    /// Pelo modelo do vendor e pelo propósito, dentro de uma thread.
    ModelPurpose,
}

impl UsageGrouping {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Model => "model",
            Self::Provider => "provider",
            Self::Purpose => "purpose",
            Self::Thread => "thread",
            Self::ModelPurpose => "model_purpose",
        }
    }
}

/// A qualidade de um custo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CostQuality {
    /// Calculado pelo preço embutido ou por um override com `since`.
    Calculated,
    /// O equivalente em API de um provider por assinatura.
    Estimate,
    /// Pelo override das settings sem `since`, que vale para todo o histórico.
    SettingsPrice,
    /// O custo que o agente ACP informou, que vence o preço (J25, J43).
    AgentReported,
}

impl CostQuality {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Calculated => "calculated",
            Self::Estimate => "estimate",
            Self::SettingsPrice => "settings_price",
            Self::AgentReported => "agent_reported",
        }
    }
}

/// O custo numa moeda, com as qualidades dos valores que entraram nele.
#[derive(Debug, Clone, PartialEq)]
pub struct Cost {
    pub currency: String,
    pub amount: f64,
    pub qualities: BTreeSet<CostQuality>,
}

/// O uso somado de um grupo ou do período.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageTotals {
    pub requests: u64,
    /// Os tokens, com a gravação de cache nas duas parcelas.
    pub usage: TokenUsage,
    /// O custo de cada moeda, pela ordem da moeda.
    pub costs: Vec<Cost>,
    /// Os requests de modelos sem preço, fora do custo.
    pub unpriced_requests: u64,
    /// Os requests cuja faixa não tem preço e que saíram pelo preço `standard`.
    pub approximate_tier_requests: u64,
}

/// Um grupo do relatório.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageGroup {
    /// O dia, o modelo, o provider de acesso, o propósito, a thread ou o modelo com o propósito.
    pub key: String,
    /// A thread do grupo, quando o grupo é a thread.
    pub thread: Option<ThreadId>,
    /// O modelo do vendor e o propósito do grupo, quando o grupo é o modelo com o propósito.
    pub model: Option<String>,
    pub purpose: Option<Purpose>,
    /// Os providers dos modelos do grupo, quando o grupo é o provider de acesso.
    pub model_providers: Vec<String>,
    pub totals: UsageTotals,
}

/// O uso dos últimos dias.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageReport {
    pub by: UsageGrouping,
    /// A thread aberta, no relatório de uma thread.
    pub thread: Option<ThreadId>,
    /// Quantos dias locais o período tem, contando hoje.
    pub days: u32,
    /// O primeiro dia do período.
    pub first_day: String,
    /// O último dia do período, hoje.
    pub last_day: String,
    /// Desde quando o Trama registra o uso.
    pub tracking_since: Timestamp,
    /// O dia desde o qual o registro está completo: o mais recente entre o do `tracking_since` e o
    /// primeiro que a retenção guarda.
    pub recorded_since: String,
    /// Se o período começa antes de `recorded_since`.
    pub incomplete: bool,
    pub groups: Vec<UsageGroup>,
    pub total: UsageTotals,
    /// O uso que ficou fora do registro no período.
    pub gaps: UsageGaps,
}

impl Default for UsageTotals {
    fn default() -> Self {
        Self {
            requests: 0,
            // As linhas da tabela diária têm sempre as duas parcelas.
            usage: TokenUsage {
                cache_write_split: Some(CacheWriteSplit::default()),
                ..TokenUsage::default()
            },
            costs: Vec::new(),
            unpriced_requests: 0,
            approximate_tier_requests: 0,
        }
    }
}

/// O custo de uma linha.
#[derive(Debug, Clone)]
enum RowCost {
    /// O que o agente informou, na moeda dele: cobre os tokens da linha.
    Reported { currency: String, amount: f64 },
    /// Pelo preço, na moeda dele, com a qualidade e se a faixa é aproximada.
    Priced {
        rates: Rates,
        currency: String,
        quality: CostQuality,
        approximate: bool,
    },
    /// Sem preço.
    Unpriced,
}

impl UsageTotals {
    fn add(&mut self, row: &DailyUsage, priced: &RowCost) {
        self.requests = self.requests.saturating_add(row.request_count);
        self.usage = self.usage.plus(row.usage);
        let (amount, currency, quality) = match priced {
            RowCost::Unpriced => {
                self.unpriced_requests = self.unpriced_requests.saturating_add(row.request_count);
                return;
            }
            RowCost::Reported { currency, amount } => {
                (*amount, currency.as_str(), CostQuality::AgentReported)
            }
            RowCost::Priced {
                rates,
                currency,
                quality,
                approximate,
            } => {
                if *approximate {
                    self.approximate_tier_requests = self
                        .approximate_tier_requests
                        .saturating_add(row.request_count);
                }
                (cost(&row.usage, rates), currency.as_str(), *quality)
            }
        };
        self.add_cost(currency, amount, quality);
    }

    fn add_cost(&mut self, currency: &str, amount: f64, quality: CostQuality) {
        if let Some(cost) = self.costs.iter_mut().find(|cost| cost.currency == currency) {
            cost.amount += amount;
            cost.qualities.insert(quality);
        } else {
            self.costs.push(Cost {
                currency: currency.to_owned(),
                amount,
                qualities: BTreeSet::from([quality]),
            });
            self.costs.sort_by(|a, b| a.currency.cmp(&b.currency));
        }
    }
}

/// O custo dos tokens pelo preço por milhão.
#[allow(
    clippy::cast_precision_loss,
    reason = "Contagens de tokens cabem com folga na mantissa de um f64."
)]
fn cost(usage: &TokenUsage, rates: &Rates) -> f64 {
    let split = usage.cache_write_split.unwrap_or_default();
    let parts = [
        (usage.input, rates.input),
        (usage.output, rates.output),
        (usage.cache_read, rates.cache_read),
        (split.five_minutes, rates.cache_write_5m),
        (split.one_hour, rates.cache_write_1h),
    ];
    parts
        .iter()
        .map(|(tokens, rate)| *tokens as f64 * rate)
        .sum::<f64>()
        / 1_000_000.0
}

/// O custo de uma linha: o que o agente informou, numa linha com a moeda dele; senão, pelo preço,
/// com a moeda, a qualidade e se a faixa é aproximada. Os tokens de um agente ACP sem custo
/// informado saem como estimativa, porque a gravação de cache dele conta como 5 min (J41).
fn priced(settings: &Settings, row: &DailyUsage) -> RowCost {
    if !row.currency.is_empty() {
        return RowCost::Reported {
            currency: row.currency.clone(),
            amount: row.reported_cost.unwrap_or(0.0),
        };
    }
    let Some(price) = lookup(
        settings,
        &row.access_provider,
        &row.model_provider,
        &row.model,
        &row.local_day,
    ) else {
        return RowCost::Unpriced;
    };
    let (rates, approximate) = price.rates_of(row.pricing_tier);
    let agent = agents::external(settings, &row.access_provider).unwrap_or(false);
    let quality = if agent || SUBSCRIPTIONS.contains(&row.access_provider.as_str()) {
        CostQuality::Estimate
    } else if price.rewrites_history() {
        CostQuality::SettingsPrice
    } else {
        CostQuality::Calculated
    };
    RowCost::Priced {
        rates,
        currency: price.currency,
        quality,
        approximate,
    }
}

/// O modelo do vendor da linha, como `anthropic/claude-opus-5-5`.
fn vendor_model(row: &DailyUsage) -> String {
    format!(
        "{}/{}",
        row.model_provider,
        canonical_model(&row.model_provider, &row.model)
    )
}

/// A chave do grupo da linha.
fn key(row: &DailyUsage, by: UsageGrouping) -> String {
    match by {
        UsageGrouping::Day => row.local_day.clone(),
        UsageGrouping::Model => vendor_model(row),
        UsageGrouping::Provider => row.access_provider.clone(),
        UsageGrouping::Purpose | UsageGrouping::Thread => row.purpose.as_str().to_owned(),
        UsageGrouping::ModelPurpose => {
            format!("{} ({})", vendor_model(row), row.purpose.as_str())
        }
    }
}

/// Os grupos de uma visão, pela chave, com o que cada um junta.
#[derive(Default)]
struct Groups {
    groups: BTreeMap<String, Grouped>,
}

#[derive(Default)]
struct Grouped {
    thread: Option<ThreadId>,
    model: Option<String>,
    purpose: Option<Purpose>,
    providers: BTreeSet<String>,
    totals: UsageTotals,
}

impl Groups {
    fn entry(&mut self, key: String) -> &mut Grouped {
        self.groups.entry(key).or_default()
    }

    fn into_groups(self) -> Vec<UsageGroup> {
        self.groups
            .into_iter()
            .map(|(key, grouped)| UsageGroup {
                key,
                thread: grouped.thread,
                model: grouped.model,
                purpose: grouped.purpose,
                model_providers: grouped.providers.into_iter().collect(),
                totals: grouped.totals,
            })
            .collect()
    }
}

/// Os grupos e o total das linhas, agrupadas por `by`.
fn grouped(settings: &Settings, rows: &[DailyUsage], by: UsageGrouping) -> (Groups, UsageTotals) {
    let mut groups = Groups::default();
    let mut total = UsageTotals::default();
    for row in rows {
        let price = priced(settings, row);
        let group = groups.entry(key(row, by));
        if by == UsageGrouping::Provider {
            group.providers.insert(row.model_provider.clone());
        }
        if by == UsageGrouping::ModelPurpose {
            group.model = Some(vendor_model(row));
            group.purpose = Some(row.purpose);
        }
        group.totals.add(row, &price);
        total.add(row, &price);
    }
    (groups, total)
}

/// Os grupos por thread das linhas de cada thread.
fn by_thread(settings: &Settings, rows: &[ThreadUsage]) -> Groups {
    let mut groups = Groups::default();
    for row in rows {
        let price = priced(settings, &row.usage);
        let group = groups.entry(row.thread.to_string());
        group.thread = Some(row.thread);
        group.totals.add(&row.usage, &price);
    }
    groups
}

impl Runtime {
    /// O uso dos últimos `days` dias locais, contando hoje, agrupado por `by`, com o custo
    /// calculado agora pelos preços das settings da instância e pelos embutidos (J22, J23).
    pub async fn usage_report(
        &self,
        days: u32,
        by: UsageGrouping,
    ) -> Result<UsageReport, RuntimeError> {
        let settings = self.inner.live_settings(None)?;
        let zone = self.inner.time_zone.clone();
        let last_day = local_day(self.inner.clock.now(), &zone);
        let first_day = first_kept_day(&last_day, days);
        let from = first_day.clone();
        let (rows, state) = self
            .inner
            .db
            .run(move |db| Ok((db.daily_usage_from(&from)?, db.usage_state()?)))
            .await?;
        let gaps = self.usage_gaps(days).await?;
        let tracked = local_day(state.tracking_since, &zone);
        let retention = settings
            .get::<u32>(RETENTION_SETTING)
            .ok()
            .flatten()
            .filter(|days| *days > 0)
            .map(|days| first_kept_day(&last_day, days));
        let recorded_since = retention
            .into_iter()
            .chain([tracked])
            .max()
            .unwrap_or_default();
        let (groups, total) = if by == UsageGrouping::Thread {
            let from = first_day.clone();
            let threads = self
                .inner
                .db
                .run(move |db| db.thread_usage_from(&from, None))
                .await?;
            let (_, total) = grouped(&settings, &rows, UsageGrouping::Day);
            (by_thread(&settings, &threads), total)
        } else {
            grouped(&settings, &rows, by)
        };
        Ok(UsageReport {
            by,
            thread: None,
            days,
            incomplete: first_day < recorded_since,
            first_day,
            last_day,
            tracking_since: state.tracking_since,
            recorded_since,
            groups: groups.into_groups(),
            total,
            gaps,
        })
    }

    /// O uso da thread por modelo e por propósito, com os pedidos auxiliares dela e o custo que os
    /// agentes informaram nos turnos (J43). Sem `days`, desde o primeiro registro da thread, o
    /// custo até agora; com `days`, só os últimos `days` dias locais, contando hoje. O total é o
    /// da thread. Uma thread que não existe falha como no `trama thread show`.
    pub async fn thread_usage_report(
        &self,
        thread: ThreadId,
        days: Option<u32>,
    ) -> Result<UsageReport, RuntimeError> {
        let settings = self.inner.live_settings(None)?;
        let zone = self.inner.time_zone.clone();
        let last_day = local_day(self.inner.clock.now(), &zone);
        let period = days.map(|days| first_kept_day(&last_day, days));
        let (rows, first_recorded, state) = self
            .inner
            .db
            .run(move |db| {
                db.thread(thread)?;
                let first_recorded = db.first_thread_usage_day(thread)?;
                let from = period
                    .or_else(|| first_recorded.clone())
                    .unwrap_or_default();
                Ok((
                    db.thread_usage_from(&from, Some(thread))?,
                    first_recorded,
                    db.usage_state()?,
                ))
            })
            .await?;
        let first_day = match days {
            Some(days) => first_kept_day(&last_day, days),
            None => first_recorded.unwrap_or_else(|| last_day.clone()),
        };
        let days = days.unwrap_or_else(|| days_between(&first_day, &last_day));
        let rows: Vec<DailyUsage> = rows.into_iter().map(|row| row.usage).collect();
        let (groups, total) = grouped(&settings, &rows, UsageGrouping::ModelPurpose);
        let recorded_since = local_day(state.tracking_since, &zone);
        Ok(UsageReport {
            by: UsageGrouping::ModelPurpose,
            thread: Some(thread),
            days,
            incomplete: first_day < recorded_since,
            first_day,
            last_day,
            tracking_since: state.tracking_since,
            recorded_since,
            groups: groups.into_groups(),
            total,
            gaps: self.usage_gaps(days).await?,
        })
    }

    /// Apaga a tabela diária e os registros por request e recomeça o registro agora (J44).
    pub async fn clear_usage(&self) -> Result<(), RuntimeError> {
        let now = self.inner.clock.now();
        self.inner.db.run(move |db| db.clear_usage(now)).await?;
        Ok(())
    }
}

/// Quantos dias locais vão de `first` a `last`, contando os dois.
fn days_between(first: &str, last: &str) -> u32 {
    let (Ok(first), Ok(last)) = (
        first.parse::<jiff::civil::Date>(),
        last.parse::<jiff::civil::Date>(),
    ) else {
        return 1;
    };
    first
        .until(last)
        .ok()
        .and_then(|span| u32::try_from(span.get_days()).ok())
        .map_or(1, |days| days.saturating_add(1))
}
