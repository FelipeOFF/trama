// Asserções devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use trama_llm::pricing::{canonical_model, catalog_models};

use super::Builtin;
use crate::usage::{bare_model, model_vendor};

#[test]
fn the_fallback_model_of_each_provider_is_in_the_builtin_catalog_the_prices_cover() {
    let catalog = catalog_models();
    for builtin in Builtin::ALL {
        let model = bare_model(builtin.fallback_model());
        let vendor = model_vendor(builtin.id(), model);
        let canonical = canonical_model(&vendor, model);
        assert!(
            catalog
                .iter()
                .any(|(known, id)| *known == vendor && *id == canonical),
            "{}: {vendor}/{canonical}",
            builtin.id()
        );
    }
}
