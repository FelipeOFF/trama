//! Os testes de integração do `trama-environments` num binário só (Seam 4): o transporte SSH e
//! Docker com os programas falsos na frente do `PATH` e o `trama-remote` como processo local.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "../common/mod.rs"]
mod common;

mod containers;
mod install;
mod reconnect;
mod session;
mod ssh;
mod support;
