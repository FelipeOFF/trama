//! Tipos e regras do Trama, sem I/O.
//!
//! O `trama-core` não lê disco nem rede: quem persiste é o `trama-db`. O único contato com o
//! ambiente é o relógio do sistema, isolado atrás de [`Clock`] para os testes poderem trocá-lo.

pub mod ids;
pub mod time;
pub mod workspace;

pub use ids::{CheckoutId, DatabaseId, IdError, WorkspaceId};
pub use time::{Clock, FixedClock, SystemClock, Timestamp};
pub use workspace::{Availability, Checkout, Identity, NotInCheckout, Vcs, Workspace};
