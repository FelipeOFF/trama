//! A detecção de quebra do cache do prompt nas rodadas da conversa (J15, J36 e J42 do grill do
//! M5), como a da referência (`compare_with_predecessor`): cada rodada guarda a impressão do
//! request no registro de uso, e a tentativa que valeu, quando não lê nada do cache, é comparada
//! com o request anterior do mesmo modelo na thread ou, na primeira rodada de uma thread filha, na
//! thread mãe. O evento fica no transcript, sem telemetria; só a quebra certa vira aviso.
//!
//! Os pedidos auxiliares (título, hook `prompt`, resumo da compactação e Jev) ficam fora: não
//! guardam impressão e não servem de anterior.

use trama_core::{
    CacheHistory, CacheRequest, CacheTtl, ContentBlock, NamedHash, Role, Timestamp, TokenUsage,
};
use trama_db::CacheStamp;
use trama_llm::Request;

use crate::model::TurnModel;
use crate::providers;
use crate::round::TurnContext;
use crate::turn_end;
use crate::usage::bare_model;
use crate::{RuntimeError, TurnEvent};

/// A impressão do request de uma rodada e o TTL que ele pediu.
#[derive(Debug, Clone)]
pub struct RoundPrint {
    pub stamp: CacheStamp,
    ttl: Option<CacheTtl>,
}

impl RoundPrint {
    /// A impressão do `request` da rodada, com as seções do system prompt e as compactações que a
    /// thread tinha.
    pub fn of(
        context: &TurnContext,
        model: &TurnModel,
        request: &Request,
        system: &[NamedHash],
        compactions: u32,
    ) -> Self {
        let print = trama_llm::cache_print(request, system.to_vec(), model.effort, compactions);
        let explicit_marker = providers::explicit_cache_marker(
            &context.turn.model.provider_id,
            &model.model,
            request.prompt_cache,
        );
        Self {
            stamp: CacheStamp {
                print,
                explicit_marker,
            },
            ttl: request.prompt_cache.map(|cache| cache.ttl),
        }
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

/// Compara a tentativa que valeu da rodada, a última medida, com o histórico: o evento entra no
/// transcript, num bloco que o modelo não lê, e a quebra certa sai para quem acompanha o turno.
pub async fn check(
    context: &TurnContext,
    history: Option<CacheHistory>,
    print: RoundPrint,
    started_at: Timestamp,
    attempts: &[TokenUsage],
) -> Result<(), RuntimeError> {
    let (Some(history), Some(usage)) = (history, attempts.last()) else {
        return Ok(());
    };
    let current = CacheRequest {
        print: print.stamp.print,
        explicit_marker: print.stamp.explicit_marker,
        ttl: print.ttl,
        started_at,
        usage: *usage,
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
