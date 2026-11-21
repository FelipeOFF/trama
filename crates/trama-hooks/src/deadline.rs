//! O prazo e o cancelamento de um hook que o disparo espera.

use std::future::Future;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::outcome::Reply;

/// Por que a espera por um hook parou antes de ele responder.
#[derive(Debug)]
pub enum Stopped {
    /// O prazo venceu.
    TimedOut(Duration),
    /// O evento foi cancelado.
    Interrupted,
}

/// Espera `work` até ele terminar, o prazo vencer ou o evento ser cancelado. Sem prazo, só o
/// cancelamento para a espera. Quando a espera para, `work` é largado no meio.
pub async fn within<T>(
    work: impl Future<Output = T>,
    limit: Option<Duration>,
    cancel: &CancellationToken,
) -> Result<T, Stopped> {
    let deadline = async {
        match limit {
            Some(limit) => tokio::time::sleep(limit).await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        done = work => Ok(done),
        () = deadline => Err(Stopped::TimedOut(limit.unwrap_or_default())),
        () = cancel.cancelled() => Err(Stopped::Interrupted),
    }
}

/// A resposta de um hook que faz um pedido (`http`, `mcp_tool` e `prompt`), até o prazo vencer, e
/// o pedido ser cancelado, ou o evento ser cancelado.
pub async fn reply_within(
    work: impl Future<Output = Reply>,
    limit: Option<Duration>,
    cancel: &CancellationToken,
) -> Reply {
    match within(work, limit, cancel).await {
        Ok(reply) => reply,
        Err(Stopped::TimedOut(limit)) => Reply::TimedOut(format!(
            "passou de {} s e foi cancelado",
            limit.as_secs_f64()
        )),
        Err(Stopped::Interrupted) => Reply::Interrupted,
    }
}
