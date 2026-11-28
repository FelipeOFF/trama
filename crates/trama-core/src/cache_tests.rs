// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use serde_json::json;

use super::*;

fn hashes(list: &[&str]) -> Vec<String> {
    list.iter().map(|hash| (*hash).to_owned()).collect()
}

#[test]
fn the_message_change_comes_from_the_common_prefix_of_hashes() {
    let before = hashes(&["a", "b", "c"]);
    let cases = [
        (vec!["a", "b", "c", "d"], Some((MessageChange::Appended, 3))),
        (vec!["a", "x", "c"], Some((MessageChange::Edited, 1))),
        (vec!["a", "b"], Some((MessageChange::Truncated, 2))),
        (vec!["a", "x", "b", "c"], Some((MessageChange::Inserted, 1))),
        (
            vec!["a", "x", "y", "z", "w"],
            Some((MessageChange::Replaced, 1)),
        ),
        (vec!["x"], Some((MessageChange::Replaced, 0))),
        (vec!["a", "b", "c"], None),
    ];
    for (after, expected) in cases {
        assert_eq!(
            message_change(&before, &hashes(&after)),
            expected,
            "{after:?}"
        );
    }
}

fn print(model: &str) -> CachePrint {
    CachePrint {
        tools: vec![
            NamedHash {
                name: "read_file".to_owned(),
                hash: "r1".to_owned(),
            },
            NamedHash {
                name: "terminal".to_owned(),
                hash: "t1".to_owned(),
            },
        ],
        system: vec![NamedHash {
            name: "base".to_owned(),
            hash: "s1".to_owned(),
        }],
        parameters: CacheParameters {
            model: model.to_owned(),
            effort: None,
            thinking: "disabled".to_owned(),
            ttl: Some(CacheTtl::OneHour),
        },
        messages: hashes(&["a"]),
        compactions: 0,
        prompt_structure: None,
    }
}

fn request(print: CachePrint, at: i64, usage: TokenUsage) -> CacheRequest {
    CacheRequest {
        print,
        explicit_marker: true,
        started_at: Timestamp::from_millis(at),
        usage,
    }
}

const fn usage(input: u64, read: u64, write: u64) -> TokenUsage {
    TokenUsage {
        input,
        output: 1,
        cache_read: read,
        cache_write: write,
        cache_write_split: None,
    }
}

fn history(previous: Option<CacheRequest>) -> CacheHistory {
    CacheHistory {
        relationship: CacheRelationship::SameThread,
        latest_model: None,
        same_model: previous,
    }
}

#[test]
fn a_tool_reordered_and_a_section_removed_are_named_and_the_break_warns() {
    let previous = request(print("m"), 0, usage(10, 0, 500));
    let mut now = print("m");
    now.tools.reverse();
    now.system.clear();

    let detected = detect(
        &request(now, 1_000, usage(510, 0, 510)),
        &history(Some(previous)),
    );

    let detected = detected.unwrap();
    assert!(detected.warn);
    assert_eq!(
        detected.event,
        CacheEvent {
            kind: CacheEventKind::Break,
            reasons: vec![
                CacheReason::ToolsReordered,
                CacheReason::SystemSectionRemoved {
                    name: "base".to_owned()
                },
            ],
            predecessor: Some(CacheRelationship::SameThread),
            baseline: Some(CacheBaseline {
                kind: CacheBaselineKind::ObservedCacheActivity,
                input_tokens: 500,
            }),
            cache_read: 0,
            cache_write: 510,
        }
    );
}

#[test]
fn a_cache_read_a_request_without_cache_or_without_predecessor_has_no_event() {
    let previous = request(print("m"), 0, usage(10, 0, 500));
    assert_eq!(
        detect(
            &request(print("m"), 1, usage(1, 500, 0)),
            &history(Some(previous))
        ),
        None
    );
    let mut off = request(print("m"), 1, usage(1, 0, 0));
    off.print.parameters.ttl = None;
    assert_eq!(detect(&off, &history(None)), None);
    assert_eq!(
        detect(&request(print("m"), 1, usage(1, 0, 0)), &history(None)),
        None
    );
}

#[test]
fn the_event_is_stored_with_named_reasons_and_snake_case_kinds() {
    let event = CacheEvent {
        kind: CacheEventKind::Break,
        reasons: vec![
            CacheReason::TtlExpired {
                ttl: CacheTtl::FiveMinutes,
                elapsed_ms: 400_000,
            },
            CacheReason::Messages {
                change: MessageChange::Appended,
                start: 3,
            },
        ],
        predecessor: Some(CacheRelationship::ParentThread),
        baseline: Some(CacheBaseline {
            kind: CacheBaselineKind::InferredFromPromptTokens,
            input_tokens: 80,
        }),
        cache_read: 0,
        cache_write: 0,
    };

    let value = serde_json::to_value(&event).unwrap();

    assert_eq!(
        value,
        json!({
            "kind": "break",
            "reasons": [
                { "reason": "ttl_expired", "ttl": "5m", "elapsed_ms": 400_000 },
                { "reason": "messages", "change": "appended", "start": 3 },
            ],
            "predecessor": "parent_thread",
            "baseline": { "kind": "inferred_from_prompt_tokens", "input_tokens": 80 },
            "cache_read": 0,
            "cache_write": 0,
        })
    );
    assert_eq!(serde_json::from_value::<CacheEvent>(value).unwrap(), event);
    let stored = serde_json::to_value(print("m")).unwrap();
    assert_eq!(stored["parameters"]["ttl"], "1h");
    assert_eq!(
        serde_json::from_value::<CachePrint>(stored).unwrap(),
        print("m")
    );
}

/// Os motivos da comparação de `now` com o anterior de `print("m")`, um minuto depois.
fn reasons_after(now: CachePrint) -> Vec<CacheReason> {
    let previous = request(print("m"), 0, usage(10, 0, 500));
    detect(
        &request(now, 60_000, usage(10, 0, 500)),
        &history(Some(previous)),
    )
    .unwrap()
    .event
    .reasons
}

fn named(name: &str, hash: &str) -> NamedHash {
    NamedHash {
        name: name.to_owned(),
        hash: hash.to_owned(),
    }
}

#[test]
fn a_tool_added_is_named() {
    let mut now = print("m");
    now.tools.push(named("edit_file", "e1"));
    assert_eq!(
        reasons_after(now),
        [CacheReason::ToolAdded {
            name: "edit_file".to_owned()
        }]
    );
}

#[test]
fn a_tool_removed_is_named() {
    let mut now = print("m");
    now.tools.remove(0);
    assert_eq!(
        reasons_after(now),
        [CacheReason::ToolRemoved {
            name: "read_file".to_owned()
        }]
    );
}

#[test]
fn a_tool_changed_is_named() {
    let mut now = print("m");
    now.tools[1].hash = "t2".to_owned();
    assert_eq!(
        reasons_after(now),
        [CacheReason::ToolChanged {
            name: "terminal".to_owned()
        }]
    );
}

#[test]
fn a_section_added_or_changed_is_named() {
    let mut added = print("m");
    added.system.push(named("Rules", "r"));
    assert_eq!(
        reasons_after(added),
        [CacheReason::SystemSectionAdded {
            name: "Rules".to_owned()
        }]
    );
    let mut changed = print("m");
    changed.system[0].hash = "s2".to_owned();
    assert_eq!(
        reasons_after(changed),
        [CacheReason::SystemSectionChanged {
            name: "base".to_owned()
        }]
    );
}

#[test]
fn effort_and_thinking_that_changed_are_parameters() {
    let mut now = print("m");
    now.parameters.effort = Some("high".to_owned());
    now.parameters.thinking = "adaptive".to_owned();
    assert_eq!(
        reasons_after(now),
        [
            CacheReason::ParameterChanged {
                parameter: CacheParameter::Effort
            },
            CacheReason::ParameterChanged {
                parameter: CacheParameter::Thinking
            },
        ]
    );
}

#[test]
fn a_predecessor_older_than_its_ttl_expired_and_the_break_does_not_warn() {
    let mut five = print("m");
    five.parameters.ttl = Some(CacheTtl::FiveMinutes);
    let previous = request(five.clone(), 0, usage(10, 0, 500));

    let detected = detect(
        &request(five, 5 * 60_000 + 1, usage(10, 0, 500)),
        &history(Some(previous)),
    )
    .unwrap();

    assert_eq!(
        detected.event.reasons,
        [CacheReason::TtlExpired {
            ttl: CacheTtl::FiveMinutes,
            elapsed_ms: 300_001,
        }]
    );
    assert!(!detected.warn);
}

#[test]
fn without_an_explicit_marker_a_break_does_not_warn() {
    let previous = request(print("m"), 0, usage(10, 0, 500));
    let mut now = request(print("m"), 1, usage(10, 0, 0));
    now.explicit_marker = false;

    let detected = detect(&now, &history(Some(previous))).unwrap();

    assert_eq!(detected.event.kind, CacheEventKind::Break);
    assert!(!detected.warn);
}

#[test]
fn a_model_switch_and_a_compaction_are_expected_misses_without_a_warning() {
    let switched = CacheHistory {
        relationship: CacheRelationship::SameThread,
        latest_model: Some("p/outro".to_owned()),
        same_model: None,
    };
    let detected = detect(&request(print("m"), 1, usage(10, 0, 9)), &switched).unwrap();
    assert_eq!(detected.event.kind, CacheEventKind::ExpectedMiss);
    assert_eq!(
        detected.event.reasons,
        [CacheReason::ModelSwitch {
            from: "p/outro".to_owned()
        }]
    );
    assert!(!detected.warn);

    let previous = request(print("m"), 0, usage(10, 0, 500));
    let mut compacted = print("m");
    compacted.compactions = 1;
    let detected = detect(
        &request(compacted.clone(), 1, usage(10, 0, 9)),
        &history(Some(previous.clone())),
    )
    .unwrap();
    assert_eq!(detected.event.kind, CacheEventKind::ExpectedMiss);
    assert_eq!(detected.event.reasons, [CacheReason::Compaction]);
    assert!(!detected.warn);

    // As compactações da thread mãe não se comparam com as da filha.
    let parent = CacheHistory {
        relationship: CacheRelationship::ParentThread,
        ..history(Some(previous))
    };
    let detected = detect(&request(compacted, 1, usage(10, 0, 9)), &parent).unwrap();
    assert_eq!(detected.event.kind, CacheEventKind::Break);
}

#[test]
fn with_a_marker_a_predecessor_that_cached_nothing_has_no_event() {
    let nothing = request(print("m"), 0, usage(10, 0, 0));
    let now = request(print("m"), 1, usage(10, 0, 500));
    assert_eq!(detect(&now, &history(Some(nothing))), None);
}

#[test]
fn a_request_that_reads_and_writes_nothing_after_a_cached_predecessor_is_a_break() {
    // Um upstream do `OpenRouter` que não informa a gravação: a quebra lê 0 e grava 0.
    let previous = request(print("m"), 0, usage(10, 50_000, 0));
    let mut changed = print("m");
    changed.tools[1].hash = "t2".to_owned();
    let nothing = request(changed, 1, usage(10, 0, 0));

    let detected = detect(&nothing, &history(Some(previous))).unwrap();

    assert_eq!(detected.event.kind, CacheEventKind::Break);
    assert_eq!(
        detected.event.reasons,
        [CacheReason::ToolChanged {
            name: "terminal".to_owned()
        }]
    );
    assert!(detected.warn);
}

#[test]
fn a_request_is_warm_while_it_left_cache_inside_its_ttl() {
    let cached = request(print("m"), 0, usage(10, 0, 500));
    let hour = 60 * 60 * 1_000;
    assert!(cached.warm_at(Timestamp::from_millis(hour), None));
    assert!(!cached.warm_at(Timestamp::from_millis(hour + 1), None));
    // Com o marcador explícito, um request que não leu nem gravou nada não deixou cache.
    let nothing = request(print("m"), 0, usage(10, 0, 0));
    assert!(!nothing.warm_at(Timestamp::from_millis(1), None));
    // Sem o TTL dele, vale o que vem de fora; sem nenhum, está frio.
    let mut off = request(print("m"), 0, usage(10, 0, 500));
    off.print.parameters.ttl = None;
    assert!(!off.warm_at(Timestamp::from_millis(1), None));
    assert!(off.warm_at(Timestamp::from_millis(1), Some(CacheTtl::FiveMinutes)));
}

#[test]
fn without_a_marker_a_predecessor_that_only_reported_input_is_an_inferred_baseline() {
    let mut previous = request(print("m"), 0, usage(400, 0, 0));
    previous.explicit_marker = false;
    let mut now = request(print("m"), 1, usage(420, 0, 0));
    now.explicit_marker = false;

    let detected = detect(&now, &history(Some(previous))).unwrap();

    assert_eq!(
        detected.event.baseline,
        Some(CacheBaseline {
            kind: CacheBaselineKind::InferredFromPromptTokens,
            input_tokens: 400,
        })
    );
    assert!(!detected.warn);
}
