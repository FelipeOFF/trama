// Asserções devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use trama_core::{
    CacheHistory, CacheParameters, CachePrint, CacheRelationship, CacheRequest, CacheTtl,
    Timestamp, TokenUsage,
};

use super::same_thread_previous;

fn previous() -> CacheRequest {
    CacheRequest {
        print: CachePrint {
            tools: Vec::new(),
            system: Vec::new(),
            parameters: CacheParameters {
                model: "m".to_owned(),
                effort: None,
                thinking: "disabled".to_owned(),
                ttl: Some(CacheTtl::OneHour),
            },
            messages: Vec::new(),
            compactions: 0,
            prompt_structure: None,
        },
        explicit_marker: true,
        started_at: Timestamp::from_millis(0),
        usage: TokenUsage {
            cache_write: 500,
            ..TokenUsage::default()
        },
    }
}

#[test]
fn only_the_previous_request_of_the_same_thread_warms_the_summary() {
    let history = |relationship| CacheHistory {
        relationship,
        latest_model: None,
        same_model: Some(previous()),
    };

    assert_eq!(
        same_thread_previous(Some(&history(CacheRelationship::SameThread))),
        Some(previous())
    );
    assert_eq!(
        same_thread_previous(Some(&history(CacheRelationship::ParentThread))),
        None
    );
    assert_eq!(same_thread_previous(None), None);
}
