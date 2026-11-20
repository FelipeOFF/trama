//! O motor de hooks: matchers, handlers (`command`, `http`, `prompt`, `mcp_tool`) e o contrato de
//! saída dos hooks do Claude Code (I03, I17 do grill do M4b).

pub mod matcher;

pub use matcher::{InvalidMatcher, Matcher, Syntax};
