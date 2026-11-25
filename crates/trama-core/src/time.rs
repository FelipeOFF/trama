//! Instantes do Trama: milissegundos inteiros desde a época Unix, em UTC.

use std::time::{SystemTime, UNIX_EPOCH};

/// Um instante, em milissegundos inteiros desde 1970-01-01T00:00:00Z.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub struct Timestamp(i64);

impl Timestamp {
    /// O instante a partir dos milissegundos desde a época Unix.
    pub const fn from_millis(millis: i64) -> Self {
        Self(millis)
    }

    /// Os milissegundos desde a época Unix, como ficam gravados.
    pub const fn as_millis(self) -> i64 {
        self.0
    }
}

/// Fonte do instante atual; o banco a recebe para os testes poderem fixar o tempo.
pub trait Clock: std::fmt::Debug + Send + Sync {
    /// O instante atual.
    fn now(&self) -> Timestamp;
}

impl<C: Clock + ?Sized> Clock for std::sync::Arc<C> {
    fn now(&self) -> Timestamp {
        (**self).now()
    }
}

/// O relógio do sistema, em UTC.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        let elapsed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Timestamp(i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
    }
}

#[cfg(any(test, feature = "test-support"))]
#[path = "clock_tests.rs"]
mod test_support;
#[cfg(any(test, feature = "test-support"))]
pub use test_support::FixedClock;

#[cfg(test)]
#[path = "time_tests.rs"]
mod tests;
