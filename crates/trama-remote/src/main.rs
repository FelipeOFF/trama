//! O cliente remoto do Trama (J08, J09): roda as tools de arquivo, de busca e de terminal num
//! ambiente remoto, sem banco, LLM nem chaves.
//!
//! Conversa só por JSON-RPC, uma mensagem por linha, na entrada e na saída padrão da sessão que o
//! Trama abriu (J12): não abre porta nem socket. Toda resposta sai redigida com as fontes do lado
//! de lá antes de cruzar a conexão (J28), e o fim da entrada, ou o `shutdown`, encerra o cliente
//! com os processos que ele abriu.

mod environment;
mod executable;
mod file_index;
mod git;
mod panics;
mod rpc;
mod search;
mod server;
mod session;

#[tokio::main]
async fn main() {
    panics::install();
    server::serve().await;
}
