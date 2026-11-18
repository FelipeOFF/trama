//! Identificadores que o agente atribui; não se confundem com os ids das threads do Trama.

use std::fmt;

use serde::{Deserialize, Serialize};

macro_rules! agent_id {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(value)
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(value.to_owned())
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(formatter)
            }
        }
    };
}

agent_id!(SessionId, "O id de uma sessão no agente externo.");
agent_id!(TerminalId, "O id de um terminal no agente externo.");
agent_id!(ToolCallId, "O id de uma tool call no agente externo.");
