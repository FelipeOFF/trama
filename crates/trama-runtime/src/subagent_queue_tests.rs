use super::*;

#[test]
fn the_oldest_child_of_the_first_parent_takes_the_slot() {
    let (first, second) = (ThreadId::new(), ThreadId::new());
    let queued = [
        (ThreadId::new(), first),
        (ThreadId::new(), first),
        (ThreadId::new(), second),
    ];

    let next = next_admitted(&queued, |waiting| waiting.1, |_| true);

    assert_eq!(next, Some(&queued[0]));
}

#[test]
fn a_parent_at_its_limit_lets_the_next_one_through() {
    let (first, second) = (ThreadId::new(), ThreadId::new());
    let queued = [
        (ThreadId::new(), first),
        (ThreadId::new(), first),
        (ThreadId::new(), second),
    ];

    let next = next_admitted(&queued, |waiting| waiting.1, |parent| parent == second);

    assert_eq!(next, Some(&queued[2]));
    assert_eq!(next_admitted(&queued, |waiting| waiting.1, |_| false), None);
}
