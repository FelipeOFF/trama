// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::Value;
use trama_core::Redactions;

use super::run;
use crate::{CancellationToken, Context};

const VALUE: &str = "valor-do-cofre-0123456789";

#[test]
fn the_error_of_an_anchor_that_does_not_match_does_not_carry_the_restored_value() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".env"), format!("API_TOKEN={VALUE}\n")).unwrap();
    let redactions = Redactions::new();
    redactions.replace_vault([("API_TOKEN".to_owned(), VALUE.to_owned())]);
    let context = Context {
        workspace_root: dir.path().to_path_buf(),
        root: dir.path().to_path_buf(),
        members: Vec::new(),
        attached: Vec::new(),
        start: None,
        redactions,
        cancel: CancellationToken::new(),
    };
    let patch = "*** Begin Patch\n*** Update File: .env\n@@ export API_TOKEN=[redacted:API_TOKEN]\n\
                 -API_TOKEN=[redacted:API_TOKEN]\n+API_TOKEN=[redacted:API_TOKEN] # dev\n\
                 *** End Patch";

    let output = run(Value::String(patch.to_owned()), &context);

    assert!(output.is_error, "{}", output.content);
    assert!(!output.content.contains(VALUE), "{}", output.content);
    assert!(
        output
            .content
            .contains("export API_TOKEN=[redacted:API_TOKEN]"),
        "{}",
        output.content
    );
}
