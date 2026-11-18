//! Os workspaces da organização na Anthropic, para a chave de API que exige um.
//!
//! Não confundir com o workspace do Trama: aqui é o agrupamento de chaves e limites da Anthropic.

use serde::Deserialize;

use crate::Failure;

/// Um workspace da organização na Anthropic.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Workspace {
    /// O id que vai em `anthropic-workspace-id`.
    pub id: String,
    /// O nome para mostrar.
    pub name: String,
}

/// Se a falha pede a escolha de um workspace, como na referência: a chave não está presa a um
/// workspace e o request precisa de `anthropic-workspace-id`, ou o workspace escolhido não existe.
pub fn needs_workspace(failure: &Failure) -> bool {
    let message = failure.message.as_str();
    let unscoped = message.contains("This API key is not scoped to a workspace")
        && message.contains("anthropic-workspace-id");
    let missing = message.find("Workspace `").is_some_and(|start| {
        message[start..]
            .find("` not found.")
            .is_some_and(|end| end > "Workspace `".len())
    });
    unscoped || missing
}
