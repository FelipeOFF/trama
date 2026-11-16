//! Tipos e regras do Trama, sem I/O.
//!
//! O `trama-core` não lê disco nem rede: quem persiste é o `trama-db`. O único contato com o
//! ambiente é o relógio do sistema, isolado atrás de [`Clock`] para os testes poderem trocá-lo.

pub mod hooks;
pub mod ids;
pub mod time;

pub use hooks::{HookEvent, UnknownHookEvent};
pub use ids::{DatabaseId, IdError};
pub use time::{Clock, FixedClock, SystemClock, Timestamp};
