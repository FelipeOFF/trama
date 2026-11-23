//! Os preços embutidos (J22, J41, J42): cada entrada tem vigência e URL da fonte, todo modelo dos
//! catálogos embutidos tem preço ou está na lista dos sem preço, e um preço novo entra com outra
//! vigência sem apagar o anterior. Nenhum teste abre uma URL.

// Asserções devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used)]

use std::collections::HashSet;

use trama_llm::pricing::{self, CURRENCY, Rates};

/// Se o texto é uma data `AAAA-MM-DD` que existe no calendário.
fn is_date(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    let [year, month, day] = parts[..] else {
        return false;
    };
    let digits =
        |part: &str, size: usize| part.len() == size && part.bytes().all(|b| b.is_ascii_digit());
    if !(digits(year, 4) && digits(month, 2) && digits(day, 2)) {
        return false;
    }
    let (year, month, day): (u32, u32, u32) = (
        year.parse().unwrap(),
        month.parse().unwrap(),
        day.parse().unwrap(),
    );
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&day)
}

fn valid(rates: &Rates) -> bool {
    let all = [
        rates.input,
        rates.output,
        rates.cache_read,
        rates.cache_write_5m,
        rates.cache_write_1h,
    ];
    rates.input > 0.0
        && rates.output > 0.0
        && all.iter().all(|rate| rate.is_finite() && *rate >= 0.0)
}

#[test]
fn every_builtin_price_has_a_valid_date_a_source_and_rates_in_usd() {
    assert!(!pricing::prices().is_empty());
    assert_eq!(CURRENCY, "USD");
    for price in pricing::prices() {
        let name = format!("{}/{} desde {}", price.vendor, price.model, price.since);
        assert!(is_date(price.since), "{name}: a vigência não é uma data");
        assert!(
            price.source.starts_with("https://"),
            "{name}: sem a URL da fonte"
        );
        assert!(valid(&price.standard), "{name}: preço inválido");
        if let Some(long) = price.long_context {
            assert!(long.threshold > 0, "{name}: limiar zero");
            assert!(
                valid(&long.rates),
                "{name}: preço de contexto longo inválido"
            );
        }
        if let Some(fast) = price.fast {
            assert!(valid(&fast), "{name}: preço fast inválido");
        }
    }
}

#[test]
fn no_two_builtin_prices_share_the_model_and_the_date() {
    let mut seen = HashSet::new();
    for price in pricing::prices() {
        assert!(
            seen.insert((price.vendor, price.model, price.since)),
            "{}/{} desde {} aparece duas vezes",
            price.vendor,
            price.model,
            price.since
        );
    }
}

#[test]
fn every_model_of_the_builtin_catalogs_has_a_price_or_is_listed_without_one() {
    let unpriced: HashSet<_> = pricing::unpriced().iter().copied().collect();
    let models = pricing::catalog_models();
    assert!(models.len() > 20, "{models:?}");
    for (vendor, model) in models {
        let priced = pricing::prices()
            .iter()
            .any(|price| price.vendor == vendor && price.model == model);
        let listed = unpriced.contains(&(vendor, model));
        assert!(
            priced != listed,
            "{vendor}/{model}: com preço {priced}, na lista sem preço {listed}"
        );
    }
}

#[test]
fn the_day_takes_the_price_in_force_on_it_and_a_new_price_keeps_the_old_one() {
    let on =
        |day| pricing::builtin("google", "gemini-3.6-flash", day).map(|price| price.standard.input);

    assert_eq!(on("2026-12-31"), Some(0.75));
    assert_eq!(on("2027-01-01"), Some(1.5));
    assert_eq!(on("2030-06-01"), Some(1.5));
    // Antes da primeira vigência, o modelo fica sem preço.
    assert_eq!(on("2020-01-01"), None);
    assert_eq!(
        pricing::builtin("google", "gemini-unknown", "2027-01-01"),
        None
    );
}

#[test]
fn the_model_of_a_reseller_is_priced_as_the_vendor_model() {
    assert_eq!(
        pricing::canonical_model("anthropic", "claude-opus-5.5"),
        "claude-opus-5-5"
    );
    assert_eq!(
        pricing::canonical_model("anthropic", "anthropic/claude-opus-5.5"),
        "claude-opus-5-5"
    );
    assert_eq!(
        pricing::canonical_model("openai", "openai/gpt-5.6-sol"),
        "gpt-5.6-sol"
    );
    assert_eq!(pricing::canonical_model("xai", "grok-4.6"), "grok-4.6");

    let opus = pricing::builtin("anthropic", "claude-opus-5-5", "2026-12-01").unwrap();
    assert_eq!(
        opus.standard,
        Rates {
            input: 4.0,
            output: 20.0,
            cache_read: 0.2,
            cache_write_5m: 5.0,
            cache_write_1h: 8.0,
        }
    );
    let haiku = pricing::builtin("anthropic", "claude-haiku-5-5", "2026-12-01").unwrap();
    assert_eq!(haiku.long_context.map(|long| long.threshold), Some(100_000));
}
