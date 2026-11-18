//! O cliente HTTP dos providers.

use std::time::Duration;

/// Quanto o cliente espera a conexão abrir (F06). Não há timeout de inatividade no stream: uma
/// conexão parada termina pelo cancelamento.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Um cliente HTTP que desiste da conexão que não abre em `connect_timeout`; a falha chega como
/// erro de rede.
pub(crate) fn client(connect_timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(connect_timeout)
        .build()
        .expect("o cliente HTTP monta com a configuração fixa do Trama")
}
