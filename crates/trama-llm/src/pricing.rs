//! Os preços embutidos dos modelos (J22, J41, J42), ao lado dos catálogos.
//!
//! Cada preço é de um `vendor/modelo`, em USD por milhão de tokens, com a data de vigência e a URL
//! da página oficial de onde saiu. Um preço novo entra como outra entrada, com a vigência dele, sem apagar a anterior; o dia
//! de um request usa a entrada mais recente que já valia nele. A primeira entrada de cada modelo
//! vale desde o dia em que o preço foi conferido na página.
//!
//! Os vendors que não cobram a gravação de cache à parte (`OpenAI`, Google e xAI) têm a gravação
//! pelo preço da entrada.

use std::sync::LazyLock;

use crate::anthropic::models::BETAS;
use crate::gemini::models::{BUDGET_ONLY, FROM_MINIMAL};
use crate::grok::models::KNOWN;
use crate::openai::catalog::FIXED;

/// A moeda dos preços embutidos.
pub const CURRENCY: &str = "USD";

/// Os preços de uma faixa, por milhão de tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rates {
    pub input: f64,
    pub output: f64,
    /// A leitura do cache.
    pub cache_read: f64,
    /// A gravação no cache de 5 min.
    pub cache_write_5m: f64,
    /// A gravação no cache de 1 h.
    pub cache_write_1h: f64,
}

/// O preço de contexto longo: o que vale num request cuja entrada total, com a gravação e a
/// leitura de cache, passou do limiar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LongContext {
    /// Os tokens de entrada a partir dos quais, exclusive, o request é de contexto longo.
    pub threshold: u64,
    pub rates: Rates,
}

/// Um preço embutido, vigente a partir de `since`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BuiltinPrice {
    /// O vendor do modelo, como `anthropic`.
    pub vendor: &'static str,
    /// O id do modelo no vendor, como `claude-opus-5-5`.
    pub model: &'static str,
    /// A data local a partir da qual o preço vale, `AAAA-MM-DD`.
    pub since: &'static str,
    /// A página oficial de preços do vendor.
    pub source: &'static str,
    pub standard: Rates,
    pub long_context: Option<LongContext>,
    /// O preço do fast mode.
    pub fast: Option<Rates>,
}

const ANTHROPIC: &str = "https://platform.claude.com/docs/en/about-claude/pricing";
const OPENAI: &str = "https://developers.openai.com/api/docs/pricing";
const GOOGLE: &str = "https://aistudio.google.com/docs/pricing";
const XAI: &str = "https://docs.x.ai/developers/pricing";

/// O dia em que os preços foram conferidos nas páginas.
const VERIFIED: &str = "2026-11-22";

/// Os preços da Anthropic: entrada, gravação de 5 min, gravação de 1 h, leitura e saída.
const fn claude(input: f64, write_5m: f64, write_1h: f64, read: f64, output: f64) -> Rates {
    Rates {
        input,
        output,
        cache_read: read,
        cache_write_5m: write_5m,
        cache_write_1h: write_1h,
    }
}

/// Os preços de um vendor que não cobra a gravação de cache à parte: entrada, leitura e saída.
const fn cached(input: f64, read: f64, output: f64) -> Rates {
    Rates {
        input,
        output,
        cache_read: read,
        cache_write_5m: input,
        cache_write_1h: input,
    }
}

const fn price(
    vendor: &'static str,
    model: &'static str,
    source: &'static str,
    standard: Rates,
) -> BuiltinPrice {
    BuiltinPrice {
        vendor,
        model,
        since: VERIFIED,
        source,
        standard,
        long_context: None,
        fast: None,
    }
}

const fn anthropic(model: &'static str, standard: Rates) -> BuiltinPrice {
    price("anthropic", model, ANTHROPIC, standard)
}

const fn openai(model: &'static str, standard: Rates, long: Rates, fast: Rates) -> BuiltinPrice {
    BuiltinPrice {
        long_context: Some(LongContext {
            threshold: 272_000,
            rates: long,
        }),
        fast: Some(fast),
        ..price("openai", model, OPENAI, standard)
    }
}

const fn google(model: &'static str, standard: Rates) -> BuiltinPrice {
    price("google", model, GOOGLE, standard)
}

const fn xai(model: &'static str, standard: Rates, long: Rates) -> BuiltinPrice {
    BuiltinPrice {
        // A página cobra o preço maior a partir de 200 mil tokens, inclusive.
        long_context: Some(LongContext {
            threshold: 199_999,
            rates: long,
        }),
        ..price("xai", model, XAI, standard)
    }
}

impl BuiltinPrice {
    const fn with_fast(self, fast: Rates) -> Self {
        Self {
            fast: Some(fast),
            ..self
        }
    }

    const fn with_long_context(self, threshold: u64, rates: Rates) -> Self {
        Self {
            long_context: Some(LongContext { threshold, rates }),
            ..self
        }
    }

    const fn since(self, since: &'static str) -> Self {
        Self { since, ..self }
    }
}

/// O fast mode da Anthropic, com os multiplicadores do cache por cima.
const OPUS_5_5_FAST: Rates = claude(8.0, 10.0, 16.0, 0.4, 40.0);
const OPUS_5_FAST: Rates = claude(10.0, 12.5, 20.0, 1.0, 50.0);
const FABLE_5_2_FAST: Rates = claude(16.0, 20.0, 32.0, 0.4, 80.0);

/// A tabela, montada na primeira leitura.
static PRICES: LazyLock<[BuiltinPrice; 41]> = LazyLock::new(|| {
    [
        anthropic("claude-fable-5-2", claude(8.0, 10.0, 16.0, 0.2, 40.0)).with_fast(FABLE_5_2_FAST),
        anthropic("claude-mythos-5-2", claude(8.0, 10.0, 16.0, 0.2, 40.0))
            .with_fast(FABLE_5_2_FAST),
        anthropic("claude-fable-5-1", claude(10.0, 12.5, 20.0, 0.25, 50.0)),
        anthropic("claude-mythos-5-1", claude(10.0, 12.5, 20.0, 0.25, 50.0)),
        anthropic("claude-fable-5", claude(10.0, 12.5, 20.0, 1.0, 50.0)),
        anthropic("claude-mythos-5", claude(10.0, 12.5, 20.0, 1.0, 50.0)),
        anthropic("claude-opus-5-5", claude(4.0, 5.0, 8.0, 0.2, 20.0)).with_fast(OPUS_5_5_FAST),
        anthropic("claude-opus-5", claude(5.0, 6.25, 10.0, 0.5, 25.0)).with_fast(OPUS_5_FAST),
        anthropic("claude-opus-4-8", claude(5.0, 6.25, 10.0, 0.5, 25.0)).with_fast(OPUS_5_FAST),
        anthropic("claude-opus-4-7", claude(5.0, 6.25, 10.0, 0.5, 25.0)),
        anthropic("claude-opus-4-6", claude(5.0, 6.25, 10.0, 0.5, 25.0)),
        anthropic("claude-opus-4-5", claude(5.0, 6.25, 10.0, 0.5, 25.0)),
        anthropic("claude-sonnet-5-5", claude(2.0, 2.5, 4.0, 0.1, 10.0)),
        anthropic("claude-sonnet-5", claude(2.0, 2.5, 4.0, 0.2, 10.0)),
        anthropic("claude-sonnet-4-6", claude(3.0, 3.75, 6.0, 0.3, 15.0)),
        anthropic("claude-sonnet-4-5", claude(3.0, 3.75, 6.0, 0.3, 15.0)),
        anthropic("claude-haiku-5-5", claude(0.1, 0.125, 0.2, 0.01, 0.5))
            .with_long_context(100_000, claude(0.5, 0.625, 1.0, 0.05, 2.5)),
        anthropic("claude-haiku-4-5", claude(1.0, 1.25, 2.0, 0.1, 5.0)),
        openai(
            "gpt-6.1-sol",
            cached(2.0, 0.1, 10.0),
            cached(4.0, 0.2, 15.0),
            cached(4.0, 0.2, 20.0),
        ),
        openai(
            "gpt-6-sol",
            cached(2.0, 0.2, 10.0),
            cached(4.0, 0.4, 15.0),
            cached(4.0, 0.4, 20.0),
        ),
        openai(
            "gpt-5.6-sol",
            cached(4.0, 0.4, 20.0),
            cached(8.0, 0.8, 30.0),
            cached(8.0, 0.8, 40.0),
        ),
        openai(
            "gpt-5.6-terra",
            cached(2.0, 0.2, 12.0),
            cached(4.0, 0.4, 18.0),
            cached(4.0, 0.4, 24.0),
        ),
        openai(
            "gpt-5.6-luna",
            cached(0.2, 0.02, 1.2),
            cached(0.4, 0.04, 1.8),
            cached(0.4, 0.04, 2.4),
        ),
        openai(
            "gpt-5.5",
            cached(5.0, 0.5, 30.0),
            cached(10.0, 1.0, 45.0),
            cached(12.5, 1.25, 75.0),
        ),
        openai(
            "gpt-5.4",
            cached(2.5, 0.25, 15.0),
            cached(5.0, 0.5, 22.5),
            cached(5.0, 0.5, 30.0),
        ),
        price("openai", "gpt-5.4-mini", OPENAI, cached(0.75, 0.075, 4.5))
            .with_fast(cached(1.5, 0.15, 9.0)),
        google("gemini-3.1-pro-preview", cached(2.0, 0.2, 12.0))
            .with_long_context(200_000, cached(4.0, 0.4, 18.0)),
        google("gemini-3.6-flash", cached(0.75, 0.075, 3.75)),
        // A página já anuncia o preço de 2027.
        google("gemini-3.6-flash", cached(1.5, 0.15, 7.5)).since("2027-01-01"),
        google("gemini-3.8-flash", cached(0.75, 0.075, 3.75)),
        google("gemini-3.8-flash", cached(1.5, 0.15, 7.5)).since("2027-01-01"),
        google("gemini-3.5-flash-lite", cached(0.3, 0.03, 2.5)),
        google("gemini-3-flash-preview", cached(0.5, 0.05, 3.0)),
        google("gemini-2.5-pro", cached(1.25, 0.125, 10.0))
            .with_long_context(200_000, cached(2.5, 0.25, 15.0)),
        google("gemini-2.5-flash", cached(0.3, 0.03, 2.5)),
        google("gemini-2.5-flash-lite", cached(0.1, 0.01, 0.4)),
        xai("grok-4.7", cached(2.0, 0.5, 6.0), cached(4.0, 1.0, 12.0)),
        xai("grok-4.6", cached(2.0, 0.5, 6.0), cached(4.0, 1.0, 12.0)),
        xai("grok-4.5", cached(2.0, 0.3, 6.0), cached(4.0, 0.6, 12.0)),
        xai(
            "grok-build-0.1",
            cached(1.0, 0.2, 2.0),
            cached(2.0, 0.4, 4.0),
        ),
        price(
            "anthropic",
            "claude-opus-4-1",
            ANTHROPIC,
            claude(15.0, 18.75, 30.0, 1.5, 75.0),
        ),
    ]
});

/// Os modelos dos catálogos embutidos que ficam sem preço, porque a página do vendor não traz
/// um: o custo deles sai como "sem preço".
static UNPRICED: [(&str, &str); 3] = [
    // Só para organizações verificadas, sem preço público.
    ("anthropic", "claude-mythos-preview"),
    // Fora da página do Gemini.
    ("google", "gemini-3.5-flash"),
    // A tabela da página da Moonshot não tem os valores.
    ("moonshot", "kimi-k3"),
];

/// Todos os preços embutidos, cada vigência numa entrada.
pub fn prices() -> &'static [BuiltinPrice] {
    PRICES.as_slice()
}

/// Os modelos dos catálogos embutidos sem preço, por `(vendor, modelo)`.
pub fn unpriced() -> &'static [(&'static str, &'static str)] {
    &UNPRICED
}

/// O preço embutido do modelo `model` do `vendor` vigente no dia `day` (`AAAA-MM-DD`): a entrada
/// mais recente que já valia nele. Antes da primeira vigência, nenhum.
pub fn builtin(vendor: &str, model: &str, day: &str) -> Option<&'static BuiltinPrice> {
    PRICES
        .iter()
        .filter(|price| price.vendor == vendor && price.model == model && price.since <= day)
        .max_by_key(|price| price.since)
}

/// O id do modelo no vendor, como os preços o guardam.
///
/// Sai do id num provider que revende o modelo: sem o prefixo `<vendor>/` do `OpenRouter` e, na Anthropic, com hífens no lugar dos
/// pontos da versão, como o `claude-opus-5.5` do Copilot.
pub fn canonical_model(vendor: &str, model: &str) -> String {
    let model = model.split_once('/').map_or(model, |(_, name)| name);
    if vendor == "anthropic" {
        model.replace('.', "-")
    } else {
        model.to_owned()
    }
}

/// Os modelos dos catálogos embutidos, por `(vendor, modelo)`: as tabelas fixas da Anthropic, da
/// `OpenAI`, do Gemini e do Grok e os modelos padrão dos providers quando o catálogo falha.
pub fn catalog_models() -> Vec<(&'static str, &'static str)> {
    let anthropic = BETAS.iter().map(|(id, _)| ("anthropic", *id));
    let openai = FIXED.iter().map(|(id, ..)| ("openai", *id));
    let google = BUDGET_ONLY
        .iter()
        .chain(&FROM_MINIMAL)
        .map(|id| ("google", *id));
    let xai = KNOWN.iter().map(|id| ("xai", *id));
    let fallbacks = [
        ("google", "gemini-3.1-pro-preview"),
        ("moonshot", "kimi-k3"),
    ];
    anthropic
        .chain(openai)
        .chain(google)
        .chain(xai)
        .chain(fallbacks)
        .collect()
}
