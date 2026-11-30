use super::*;

fn waiting(parent: ThreadId) -> Waiting {
    Waiting {
        child: ThreadId::new(),
        parent,
        task: None,
        root: None,
    }
}

#[test]
fn the_slots_go_to_the_parents_in_turn() {
    let queue = Queue::default();
    let (first, second) = (ThreadId::new(), ThreadId::new());
    let [a1, a2] = [waiting(first), waiting(first)];
    let b = waiting(second);
    let order = [a1.child, b.child, a2.child];
    for one in [a1, a2, b] {
        queue.push(one);
    }

    let taken: Vec<ThreadId> =
        std::iter::from_fn(|| queue.next(|_| true).map(|one| one.child)).collect();

    assert_eq!(taken, order);
    assert!(queue.is_empty());
}

#[test]
fn a_parent_at_its_limit_lets_the_next_one_through() {
    let queue = Queue::default();
    let (first, second) = (ThreadId::new(), ThreadId::new());
    let blocked = waiting(first);
    let free = waiting(second);
    let expected = free.child;
    queue.push(blocked);
    queue.push(free);

    let taken = queue.next(|one| one.parent == second).unwrap();

    assert_eq!(taken.child, expected);
    assert!(queue.next(|one| one.parent == second).is_none());
    assert!(!queue.is_empty());
}
