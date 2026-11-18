// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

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
    assert!(
        i128::from(now) >= i128::try_from(before).unwrap()
            && i128::from(now) <= i128::try_from(after).unwrap()
    );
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
