//! A busca do preço de um request (J22, J41, J42, J45): o override exato
//! `models.<provider/model-id>.pricing`, depois o do modelo do vendor e, por fim, o preço
//! embutido vigente no dia. Um override com `since` vale só a partir dele.

use serde::Deserialize;
use trama_core::{PricingTier, TokenUsage};
use trama_llm::pricing::{self, CURRENCY, Rates};

use crate::RuntimeError;
use crate::providers::MODELS_SECTION;
use crate::runtime::{Inner, Runtime};
use crate::settings::Settings;
use crate::usage::{bare_model, local_day, model_vendor};

/// O preço de um modelo num dia, com as faixas e de onde ele veio.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelPrice {
    /// A moeda do preço, em que o custo sai.
    pub currency: String,
    /// O preço da faixa `standard`.
    pub standard: Rates,
    /// Os tokens de entrada acima dos quais o request fica na faixa `long_context`.
    pub long_context_threshold: Option<u64>,
    pub long_context: Option<Rates>,
    pub fast: Option<Rates>,
    pub origin: PriceOrigin,
}

/// De onde um preço veio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PriceOrigin {
    /// De `models.<id>.pricing`, com o id e a vigência do override.
    Settings { id: String, since: Option<String> },
    /// Dos preços embutidos, com a vigência e a página da fonte.
    Builtin {
        since: &'static str,
        source: &'static str,
    },
}

impl ModelPrice {
    /// Se o preço vale para todo o histórico porque veio das settings sem `since`: o custo sai
    /// marcado como "preço das settings".
    pub const fn rewrites_history(&self) -> bool {
        matches!(self.origin, PriceOrigin::Settings { since: None, .. })
    }

    /// A faixa de um request com este uso, decidida na gravação (J42): `long_context` quando a
    /// entrada total, com a gravação e a leitura de cache, passou do limiar.
    pub const fn tier_of(&self, usage: &TokenUsage) -> PricingTier {
        let input = usage
            .input
            .saturating_add(usage.cache_read)
            .saturating_add(usage.cache_write);
        match self.long_context_threshold {
            Some(threshold) if input > threshold => PricingTier::LongContext,
            _ => PricingTier::Standard,
        }
    }

    /// O preço da faixa e se ele é aproximado: uma faixa sem preço cai no `standard`.
    pub fn rates_of(&self, tier: PricingTier) -> (Rates, bool) {
        let rates = match tier {
            PricingTier::LongContext => self.long_context,
            PricingTier::Fast => self.fast,
            PricingTier::Standard => Some(self.standard),
        };
        rates.map_or((self.standard, true), |rates| (rates, false))
    }
}

/// O preço do request do modelo `model` (sem o sufixo `[...]`) pelo provider de acesso `access`,
/// do vendor `vendor`, no dia local `day`. Um override que não se lê fica de fora.
pub fn lookup(
    settings: &Settings,
    access: &str,
    vendor: &str,
    model: &str,
    day: &str,
) -> Option<ModelPrice> {
    let canonical = pricing::canonical_model(vendor, model);
    let exact = format!("{access}/{model}");
    let of_vendor = format!("{vendor}/{canonical}");
    let ids = if exact == of_vendor {
        vec![exact]
    } else {
        vec![exact, of_vendor]
    };
    ids.into_iter()
        .find_map(|id| configured(settings, id, day))
        .or_else(|| pricing::builtin(vendor, &canonical, day).map(builtin))
}

/// O limiar de contexto longo do preço que vale hoje para o modelo `model` pelo provider de acesso
/// `access`, pelas settings da instância e pelos preços embutidos; `None` sem preço ou sem limiar.
pub fn long_context_threshold(inner: &Inner, access: &str, model: &str) -> Option<u64> {
    let settings = inner.live_settings(None).unwrap_or_default();
    let model = bare_model(model);
    let vendor = model_vendor(access, model);
    let day = local_day(inner.clock.now(), &inner.time_zone);
    lookup(&settings, access, &vendor, model, &day)?.long_context_threshold
}

fn builtin(price: &'static pricing::BuiltinPrice) -> ModelPrice {
    ModelPrice {
        currency: CURRENCY.to_owned(),
        standard: price.standard,
        long_context_threshold: price.long_context.map(|long| long.threshold),
        long_context: price.long_context.map(|long| long.rates),
        fast: price.fast,
        origin: PriceOrigin::Builtin {
            since: price.since,
            source: price.source,
        },
    }
}

/// O override `models.<id>.pricing` que vale no dia, se há um.
fn configured(settings: &Settings, id: String, day: &str) -> Option<ModelPrice> {
    let section: PricingSection = settings
        .get_at(&[MODELS_SECTION, &id, "pricing"])
        .ok()
        .flatten()?;
    if section.since.as_deref().is_some_and(|since| since > day) {
        return None;
    }
    Some(ModelPrice {
        currency: section.currency.unwrap_or_else(|| CURRENCY.to_owned()),
        standard: RatesSection {
            input: section.input,
            output: section.output,
            cache_read: section.cache_read,
            cache_write_5m: section.cache_write_5m,
            cache_write_1h: section.cache_write_1h,
        }
        .rates()?,
        long_context_threshold: section.long_context_threshold,
        long_context: section.long_context.and_then(|rates| rates.rates()),
        fast: section.fast.and_then(|rates| rates.rates()),
        origin: PriceOrigin::Settings {
            id,
            since: section.since,
        },
    })
}

/// `models.<id>.pricing`, como as settings o trazem.
#[derive(Debug, Deserialize)]
struct PricingSection {
    input: Option<f64>,
    output: Option<f64>,
    cache_read: Option<f64>,
    cache_write_5m: Option<f64>,
    cache_write_1h: Option<f64>,
    long_context_threshold: Option<u64>,
    long_context: Option<RatesSection>,
    fast: Option<RatesSection>,
    currency: Option<String>,
    since: Option<String>,
}

/// O preço de uma faixa nas settings.
#[derive(Debug, Deserialize)]
struct RatesSection {
    input: Option<f64>,
    output: Option<f64>,
    cache_read: Option<f64>,
    cache_write_5m: Option<f64>,
    cache_write_1h: Option<f64>,
}

impl RatesSection {
    /// O preço, com a leitura a 0,1x, a gravação de 5 min a 1,25x e a de 1 h a 2x a entrada
    /// quando faltam. Sem a entrada ou a saída, nenhum.
    fn rates(&self) -> Option<Rates> {
        let input = self.input?;
        Some(Rates {
            input,
            output: self.output?,
            cache_read: self.cache_read.unwrap_or(input * 0.1),
            cache_write_5m: self.cache_write_5m.unwrap_or(input * 1.25),
            cache_write_1h: self.cache_write_1h.unwrap_or(input * 2.0),
        })
    }
}

impl Runtime {
    /// O preço que vale para um request do modelo `model` pelo provider de acesso `access` no dia
    /// local `day` (`AAAA-MM-DD`), pelas settings da instância e pelos preços embutidos (J45).
    pub fn price(
        &self,
        access: &str,
        model: &str,
        day: &str,
    ) -> Result<Option<ModelPrice>, RuntimeError> {
        let settings = self.inner.live_settings(None)?;
        let model = bare_model(model);
        let vendor = model_vendor(access, model);
        Ok(lookup(&settings, access, &vendor, model, day))
    }
}
