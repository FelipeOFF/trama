//! Os testes de integração do `trama-remote` num binário só: um módulo por arquivo desta pasta.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;
mod dependencies;
mod environment;
mod files;
mod git;
mod lifecycle;
mod markers;
mod protocol;
mod redaction;
mod search;
mod terminal;
