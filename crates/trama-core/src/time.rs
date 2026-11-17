//! Instantes do Trama: milissegundos inteiros desde a época Unix, em UTC.

#[cfg(any(test, feature = "test-support"))]
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Um instante, em milissegundos inteiros desde 1970-01-01T00:00:00Z.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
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

/// Um relógio parado, que só anda quando o teste manda. Só existe com a feature `test-support`.
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug)]
pub struct FixedClock(AtomicI64);

#[cfg(any(test, feature = "test-support"))]
impl FixedClock {
    /// Um relógio parado no instante dado.
    pub fn at(now: Timestamp) -> Self {
        Self(AtomicI64::new(now.as_millis()))
    }

    /// Avança o relógio pelos milissegundos dados.
    pub fn advance(&self, millis: i64) {
        self.0.fetch_add(millis, Ordering::SeqCst);
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Clock for FixedClock {
    fn now(&self) -> Timestamp {
        Timestamp(self.0.load(Ordering::SeqCst))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_clock_counts_milliseconds_since_the_unix_epoch() {
        let before = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis();
        let now = SystemClock.now().as_millis();
        let after = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis();
        assert!(i128::from(now) >= before as i128 && i128::from(now) <= after as i128);
    }

    #[test]
    fn fixed_clock_moves_only_when_told() {
        let clock = FixedClock::at(Timestamp::from_millis(1_000));
        assert_eq!(clock.now(), Timestamp::from_millis(1_000));
        clock.advance(250);
        assert_eq!(clock.now().as_millis(), 1_250);
    }

    #[test]
    fn a_shared_clock_reads_the_same_instant() {
        let clock = std::sync::Arc::new(FixedClock::at(Timestamp::from_millis(10)));
        let shared: std::sync::Arc<FixedClock> = clock.clone();
        clock.advance(5);
        assert_eq!(shared.now().as_millis(), 15);
    }

    #[test]
    fn timestamps_order_by_millis() {
        assert!(Timestamp::from_millis(1) < Timestamp::from_millis(2));
    }
}
