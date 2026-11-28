use super::*;

#[test]
fn an_accepted_turn_cannot_open_a_slot_after_eof() {
    let mut state = State::default();
    state.close();

    assert!(state.take(TurnId::new()).is_none());
}

#[test]
fn a_handle_attached_after_eof_still_receives_its_buffered_events() {
    let handle = TurnId::new();
    let mut state = State::default();
    state.deliver(handle, Item::Event(Box::new(WireEvent::Resumed)));
    state.close();

    let mut items = state.take(handle).unwrap();
    assert!(matches!(items.try_recv(), Ok(Item::Event(event)) if *event == WireEvent::Resumed));
    assert!(matches!(
        items.try_recv(),
        Err(mpsc::error::TryRecvError::Disconnected)
    ));
}
