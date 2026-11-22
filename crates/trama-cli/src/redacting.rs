//! A saída do `trama run` redigida (J17): o que o processo escreve no stdout e no stderr, o texto
//! da resposta, o `--json`, o resumo das tools, os avisos e as mensagens de falha, passa pelo
//! redator incremental antes de sair.
//!
//! Antes de o runtime abrir, valem só os padrões embutidos; depois, o conjunto do runtime, com o
//! cofre, as fontes e as regras das settings. Um `flush` solta o que o redator segurava, como no
//! fim de cada pedaço de texto mostrado.

use std::io::{self, Write};
use std::sync::{Arc, PoisonError, RwLock};

use trama_core::Redactions;
use trama_core::redaction::ByteStream;

/// O conjunto que as saídas redigidas dividem, trocado pelo do runtime quando ele abre.
#[derive(Debug, Clone, Default)]
pub struct Shared(Arc<RwLock<Redactions>>);

impl Shared {
    /// Passa a redigir com o conjunto do runtime.
    pub fn set(&self, redactions: Redactions) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = redactions;
    }

    fn stream(&self) -> ByteStream {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .byte_stream()
    }
}

/// Uma saída que redige o que passa por ela.
#[derive(Debug)]
pub struct Redacting<W: Write> {
    inner: W,
    shared: Shared,
    /// O redator do que chegou desde o último `flush`.
    stream: Option<ByteStream>,
}

impl<W: Write> Redacting<W> {
    pub const fn new(inner: W, shared: Shared) -> Self {
        Self {
            inner,
            shared,
            stream: None,
        }
    }

    /// Solta o que o redator segurava.
    fn release(&mut self) -> io::Result<()> {
        if let Some(mut stream) = self.stream.take() {
            self.inner.write_all(&stream.finish())?;
        }
        Ok(())
    }
}

impl<W: Write> Write for Redacting<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let shared = &self.shared;
        let out = self.stream.get_or_insert_with(|| shared.stream()).push(buf);
        self.inner.write_all(&out)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.release()?;
        self.inner.flush()
    }
}

impl<W: Write> Drop for Redacting<W> {
    fn drop(&mut self) {
        // O processo está saindo: uma escrita que falha não muda o desfecho.
        let _ = self.flush();
    }
}
