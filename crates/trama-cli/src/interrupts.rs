//! O Ctrl-C do `trama` (H22): enquanto o comando ouve, o SIGINT deixa de encerrar o processo e
//! chega como evento.

use std::io;

/// Os Ctrl-C que chegam ao processo.
#[derive(Debug)]
#[cfg(unix)]
pub struct Interrupts(tokio::signal::unix::Signal);

#[cfg(unix)]
impl Interrupts {
    /// Passa a receber os Ctrl-C do processo, que deixam de encerrá-lo.
    pub fn listen() -> io::Result<Self> {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt()).map(Self)
    }

    /// O próximo Ctrl-C.
    pub async fn next(&mut self) {
        if self.0.recv().await.is_none() {
            std::future::pending::<()>().await;
        }
    }
}

/// Os Ctrl-C que chegam ao processo.
#[derive(Debug)]
#[cfg(not(unix))]
pub struct Interrupts;

#[cfg(not(unix))]
impl Interrupts {
    /// Passa a receber os Ctrl-C do processo.
    pub fn listen() -> io::Result<Self> {
        Ok(Self)
    }

    /// O próximo Ctrl-C.
    pub async fn next(&mut self) {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}
