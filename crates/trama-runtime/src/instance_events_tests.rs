use super::*;

#[test]
fn a_slow_subscriber_does_not_delay_the_sender_or_a_reader_keeping_up() {
    let events = InstanceEvents::default();
    let mut slow = events.subscribe();
    let mut fast = events.subscribe();
    let event = InstanceEvent::ThreadChanged {
        thread: ThreadId::new(),
    };

    for _ in 0..=CAPACITY {
        events.send(event.clone());
        assert_eq!(fast.try_recv(), Ok(event.clone()));
    }

    assert_eq!(
        slow.try_recv(),
        Err(broadcast::error::TryRecvError::Lagged(1))
    );
    assert_eq!(slow.try_recv(), Ok(event));
}

#[test]
fn a_slow_inbox_keeps_its_events_in_order() {
    let events = InstanceEvents::default();
    let mut inbox = events.subscribe_inbox(Vec::new);
    let thread = ThreadId::new();
    let deleted = InstanceEvent::ThreadDeleted { thread };
    events.send(deleted.clone());
    for _ in 0..=CAPACITY {
        events.send(InstanceEvent::ThreadChanged { thread });
        events.send(InstanceEvent::TurnEnded {
            thread,
            turn: TurnId::new(),
        });
    }
    assert_eq!(inbox.try_recv(), Ok(deleted));
    for _ in 0..=CAPACITY {
        assert!(matches!(
            inbox.try_recv(),
            Ok(InstanceEvent::TurnEnded { .. })
        ));
    }
    assert_eq!(inbox.try_recv(), Err(mpsc::error::TryRecvError::Empty));
}
