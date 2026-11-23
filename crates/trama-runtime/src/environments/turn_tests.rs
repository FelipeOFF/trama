// Asserções devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;

use serde_json::{Value, json};

use super::{Placement, TurnEnvironments, without_environment};
use crate::environments::TurnEnvironment;

fn vps() -> TurnEnvironments {
    TurnEnvironments::new(
        vec![TurnEnvironment::Named("vps".parse().unwrap())],
        Vec::new(),
        HashMap::from([("vps".to_owned(), Err("caiu".to_owned()))]),
    )
}

#[test]
fn the_patch_line_picks_the_environment_and_leaves_the_patch_without_it() {
    let patch = "*** Begin Patch\n*** Environment: @localmachine\n*** Add File: a.txt\n+oi\n\
                 *** End Patch\n";

    let environment = vps().resolve(&Value::String(patch.to_owned())).unwrap();

    assert_eq!(environment, TurnEnvironment::Local);
    assert_eq!(
        without_environment(Value::String(patch.to_owned())),
        json!("*** Begin Patch\n*** Add File: a.txt\n+oi\n*** End Patch\n")
    );
}

#[test]
fn a_patch_without_the_line_runs_in_the_main_environment_unchanged() {
    let patch = "*** Begin Patch\n*** Add File: a.txt\n+oi\n*** End Patch";

    let environment = vps().resolve(&json!(patch)).unwrap();

    assert_eq!(environment.name(), "vps");
    assert_eq!(without_environment(json!(patch)), json!(patch));
}

#[test]
fn an_environment_that_is_not_text_is_an_input_error() {
    let error = vps()
        .resolve(&json!({ "path": "a.txt", "environment": 3 }))
        .unwrap_err();

    assert!(error.contains("`environment` must be a string"), "{error}");
}

#[test]
fn a_cited_environment_whose_connection_failed_says_why_without_running() {
    let error = vps()
        .placement(&json!({ "path": "a.txt" }))
        .map(|_| ())
        .unwrap_err();

    assert!(error.contains("`@vps` is not connected"), "{error}");
    assert!(error.contains("caiu"), "{error}");
    assert!(matches!(
        vps()
            .placement(&json!({ "environment": "@localmachine" }))
            .unwrap(),
        Placement::Local
    ));
}
