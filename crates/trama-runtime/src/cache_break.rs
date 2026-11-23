//! A detecção de quebra do cache do prompt nas rodadas da conversa (J15, J36 e J42 do grill do
//! M5), como a da referência (`compare_with_predecessor`): cada rodada guarda a impressão do
//! request no registro de uso, e a tentativa que valeu, quando não lê nada do cache, é comparada
//! com o request anterior do mesmo modelo na thread ou, na primeira rodada de uma thread filha, na
//! thread mãe. O evento fica no transcript, sem telemetria; só a quebra certa vira aviso.
//!
//! Os pedidos auxiliares (título, hook `prompt`, resumo da compactação e Jev) ficam fora: não
//! guardam impressão e não servem de anterior.

use trama_core::{
    CacheHistory, CacheRequest, ContentBlock, NamedHash, Role, Timestamp, TokenUsage,
};
use trama_db::CacheStamp;
use trama_llm::Request;

use crate::model::TurnModel;
use crate::providers;
use crate::round::TurnContext;
use crate::turn_end;
use crate::usage::bare_model;
use crate::{RuntimeError, TurnEvent};

/// A impressão do `request` da rodada, com as seções do system prompt e as compactações que a
/// thread tinha, e se ele levava um marcador explícito. O TTL que ele pediu fica na impressão.
pub fn stamp_of(
    context: &TurnContext,
    model: &TurnModel,
    request: &Request,
    system: &[NamedHash],
    compactions: u32,
) -> CacheStamp {
    CacheStamp {
        print: trama_llm::cache_print(request, system.to_vec(), model.effort, compactions),
        explicit_marker: providers::explicit_cache_marker(
            &context.turn.model.provider_id,
            &model.model,
            request.prompt_cache,
        ),
    }
}

/// O histórico de cache do modelo do turno, antes do request da rodada.
pub async fn history(context: &TurnContext) -> Result<Option<CacheHistory>, RuntimeError> {
    let thread = context.turn.thread_id;
    let access = context.turn.model.provider_id.clone();
    let model = bare_model(&context.turn.model.model_id).to_owned();
    context
        .inner
        .db
        .run(move |db| db.cache_history(thread, &access, &model))
        .await
}

/// Compara a tentativa que valeu da rodada com o histórico: o evento entra no transcript, num
/// bloco que o modelo não lê, e a quebra certa sai para quem acompanha o turno. Sem o uso da
/// tentativa que valeu, não compara: o de uma tentativa descartada não é o do request (#111).
pub async fn check(
    context: &TurnContext,
    history: Option<CacheHistory>,
    stamp: CacheStamp,
    started_at: Timestamp,
    valid_attempt: Option<TokenUsage>,
) -> Result<(), RuntimeError> {
    let (Some(history), Some(usage)) = (history, valid_attempt) else {
        return Ok(());
    };
    let current = CacheRequest {
        print: stamp.print,
        explicit_marker: stamp.explicit_marker,
        started_at,
        usage,
    };
    let Some(detected) = trama_core::cache::detect(&current, &history) else {
        return Ok(());
    };
    tracing::info!(kind = ?detected.event.kind, reasons = ?detected.event.reasons, "prompt cache miss");
    turn_end::append(
        context,
        Role::User,
        vec![ContentBlock::Cache(detected.event.clone())],
    )
    .await?;
    if detected.warn {
        context.notify(TurnEvent::CacheBreak(detected.event));
    }
    Ok(())
}
