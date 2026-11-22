//! Os testes de integração do `trama-jev` num binário só: um módulo por arquivo desta
//! pasta. Os módulos de apoio ficam em `tests/<nome>/` e entram uma vez, aqui.

// Os módulos de apoio falham na hora, como os testes que os usam.
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "../replay/mod.rs"]
mod replay;

mod http;
mod recorded;
