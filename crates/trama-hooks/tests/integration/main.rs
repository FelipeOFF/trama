//! Os testes de integração do `trama-hooks` num binário só: um módulo por arquivo desta
//! pasta. Os módulos de apoio ficam em `tests/<nome>/` e entram uma vez, aqui.

// Os módulos de apoio falham na hora, como os testes que os usam.
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "../common/mod.rs"]
mod common;
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "../server/mod.rs"]
mod server;

mod background;
mod conditions;
mod contract;
mod http;
mod http_policy;
mod limits;
mod mcp_tool;
mod parse;
mod prompt;
mod succeeded;
