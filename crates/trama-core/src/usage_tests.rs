// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use super::*;

fn written(cache_write: u64, split: Option<(u64, u64)>) -> TokenUsage {
    TokenUsage {
        input: 10,
        output: 3,
        cache_read: 7,
        cache_write,
        cache_write_split: split.map(|(five_minutes, one_hour)| CacheWriteSplit {
            five_minutes,
            one_hour,
        }),
    }
}

#[test]
fn without_the_detail_the_whole_write_goes_to_the_requested_ttl() {
    assert_eq!(
        written(40, None).resolved(Some(CacheTtl::OneHour)),
        written(40, Some((0, 40)))
    );
    assert_eq!(
        written(40, None).resolved(Some(CacheTtl::FiveMinutes)),
        written(40, Some((40, 0)))
    );
}

#[test]
fn without_the_detail_and_without_a_requested_ttl_the_write_counts_as_five_minutes() {
    assert_eq!(written(40, None).resolved(None), written(40, Some((40, 0))));
    assert_eq!(written(0, None).resolved(None), written(0, Some((0, 0))));
}

#[test]
fn the_detail_stays_as_it_came_and_the_total_is_the_sum_of_the_parcels() {
    let detailed = written(40, Some((15, 25)));
    assert_eq!(detailed.resolved(Some(CacheTtl::FiveMinutes)), detailed);
    // O que o detalhe não cobre conta no TTL pedido, e um detalhe maior que o total vira o total.
    assert_eq!(
        written(40, Some((5, 25))).resolved(Some(CacheTtl::OneHour)),
        written(40, Some((5, 35)))
    );
    assert_eq!(
        written(10, Some((15, 25))).resolved(None),
        written(40, Some((15, 25)))
    );
}

#[test]
fn the_sum_keeps_the_parcels_only_when_both_sides_have_them() {
    let sum = written(40, Some((15, 25))).plus(written(10, Some((10, 0))));
    assert_eq!(
        sum,
        TokenUsage {
            input: 20,
            output: 6,
            cache_read: 14,
            cache_write: 50,
            cache_write_split: Some(CacheWriteSplit {
                five_minutes: 25,
                one_hour: 25,
            }),
        }
    );
    assert_eq!(
        written(40, None).plus(written(10, None)).cache_write_split,
        None
    );
    let mixed = written(40, Some((15, 25))).plus(written(10, None));
    assert_eq!((mixed.cache_write, mixed.cache_write_split), (50, None));
}

#[test]
fn the_sum_saturates() {
    let huge = TokenUsage {
        input: u64::MAX,
        ..TokenUsage::default()
    };
    assert_eq!(huge.plus(huge).input, u64::MAX);
}

#[test]
fn the_names_round_trip() {
    for purpose in Purpose::ALL {
        assert_eq!(purpose.as_str().parse::<Purpose>().unwrap(), purpose);
    }
    let names: Vec<_> = Purpose::ALL
        .iter()
        .map(|purpose| purpose.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "conversation",
            "title",
            "hook_prompt",
            "compaction_summary",
            "commit_message",
            "jev",
            "auto_tag",
            "turn_summary",
            "palette_ask"
        ]
    );
    for tier in PricingTier::ALL {
        assert_eq!(tier.as_str().parse::<PricingTier>().unwrap(), tier);
    }
    for ttl in CacheTtl::ALL {
        assert_eq!(ttl.as_str().parse::<CacheTtl>().unwrap(), ttl);
    }
    assert_eq!(CacheTtl::FiveMinutes.as_str(), "5m");
    assert_eq!(CacheTtl::OneHour.as_str(), "1h");
    assert!("outro".parse::<Purpose>().is_err());
}
