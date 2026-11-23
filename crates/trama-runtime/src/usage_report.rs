//! O relatório do uso (J22, J23, J44, J45): a tabela diária dos últimos dias, agrupada, com o
//! custo calculado na leitura pelo preço que vale em cada dia, e as linhas de qualidade.

use std::collections::{BTreeMap, BTreeSet};

use trama_core::{CacheWriteSplit, Timestamp, TokenUsage};
use trama_db::DailyUsage;
use trama_llm::pricing::{Rates, canonical_model};

use crate::RuntimeError;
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
}

impl UsageGrouping {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Model => "model",
            Self::Provider => "provider",
            Self::Purpose => "purpose",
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
}

impl CostQuality {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Calculated => "calculated",
            Self::Estimate => "estimate",
            Self::SettingsPrice => "settings_price",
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
    /// O dia, o modelo, o provider de acesso ou o propósito.
    pub key: String,
    /// Os providers dos modelos do grupo, quando o grupo é o provider de acesso.
    pub model_providers: Vec<String>,
    pub totals: UsageTotals,
}

/// O uso dos últimos dias.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageReport {
    pub by: UsageGrouping,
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

impl UsageTotals {
    fn add(&mut self, row: &DailyUsage, priced: Option<(Rates, &str, CostQuality, bool)>) {
        self.requests = self.requests.saturating_add(row.request_count);
        self.usage = self.usage.plus(row.usage);
        let Some((rates, currency, quality, approximate)) = priced else {
            self.unpriced_requests = self.unpriced_requests.saturating_add(row.request_count);
            return;
        };
        if approximate {
            self.approximate_tier_requests = self
                .approximate_tier_requests
                .saturating_add(row.request_count);
        }
        let amount = cost(&row.usage, &rates);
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

/// O preço de uma linha, a moeda, a qualidade e se a faixa é aproximada; sem preço, nenhum.
fn priced(settings: &Settings, row: &DailyUsage) -> Option<(Rates, String, CostQuality, bool)> {
    let price = lookup(
        settings,
        &row.access_provider,
        &row.model_provider,
        &row.model,
        &row.local_day,
    )?;
    let (rates, approximate) = price.rates_of(row.pricing_tier);
    let quality = if SUBSCRIPTIONS.contains(&row.access_provider.as_str()) {
        CostQuality::Estimate
    } else if price.rewrites_history() {
        CostQuality::SettingsPrice
    } else {
        CostQuality::Calculated
    };
    Some((rates, price.currency, quality, approximate))
}

/// A chave do grupo da linha.
fn key(row: &DailyUsage, by: UsageGrouping) -> String {
    match by {
        UsageGrouping::Day => row.local_day.clone(),
        UsageGrouping::Model => format!(
            "{}/{}",
            row.model_provider,
            canonical_model(&row.model_provider, &row.model)
        ),
        UsageGrouping::Provider => row.access_provider.clone(),
        UsageGrouping::Purpose => row.purpose.as_str().to_owned(),
    }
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
        let mut groups: BTreeMap<String, (BTreeSet<String>, UsageTotals)> = BTreeMap::new();
        let mut total = UsageTotals::default();
        for row in &rows {
            let price = priced(&settings, row);
            let price = price
                .as_ref()
                .map(|(rates, currency, quality, approximate)| {
                    (*rates, currency.as_str(), *quality, *approximate)
                });
            let (providers, totals) = groups.entry(key(row, by)).or_default();
            if by == UsageGrouping::Provider {
                providers.insert(row.model_provider.clone());
            }
            totals.add(row, price);
            total.add(row, price);
        }
        Ok(UsageReport {
            by,
            days,
            incomplete: first_day < recorded_since,
            first_day,
            last_day,
            tracking_since: state.tracking_since,
            recorded_since,
            groups: groups
                .into_iter()
                .map(|(key, (providers, totals))| UsageGroup {
                    key,
                    model_providers: providers.into_iter().collect(),
                    totals,
                })
                .collect(),
            total,
            gaps,
        })
    }

    /// Apaga a tabela diária e os registros por request e recomeça o registro agora (J44).
    pub async fn clear_usage(&self) -> Result<(), RuntimeError> {
        let now = self.inner.clock.now();
        self.inner.db.run(move |db| db.clear_usage(now)).await?;
        Ok(())
    }
}
