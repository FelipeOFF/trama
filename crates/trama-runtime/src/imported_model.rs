//! O modelo em que continua uma thread importada de outro app (L126). O último turno guarda o
//! modelo de lá para exibição; o turno seguinte usa o mesmo modelo se um provider do Trama o
//! oferece, e senão escolhe como uma thread sem modelo, pelas settings ou pelo padrão.

use trama_core::ModelRef;

use crate::Settings;
use crate::providers::{self, Providers};

/// O mesmo modelo num provider do Trama que o tem: primeiro o provider de mesmo id, depois os
/// que o seletor lista, na ordem dele. `None` quando nenhum tem o modelo, ou o catálogo falha.
pub async fn continuation(
    providers: &Providers,
    settings: &Settings,
    model: ModelRef,
) -> Option<ModelRef> {
    let mut candidates = Vec::new();
    if providers::exists(&model.provider_id, settings) {
        candidates.push(model.provider_id.clone());
    }
    for id in providers.listed(settings).await {
        if !candidates.contains(&id) {
            candidates.push(id);
        }
    }
    for id in candidates {
        let Ok(models) = providers.chat_models(&id, settings).await else {
            continue;
        };
        if models.iter().any(|listed| listed.id == model.model_id) {
            return Some(ModelRef {
                provider_id: id,
                ..model
            });
        }
    }
    None
}
