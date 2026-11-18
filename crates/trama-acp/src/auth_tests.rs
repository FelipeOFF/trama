use super::{AuthState, AuthStatus, AuthUpdates};

#[test]
fn a_completed_query_cannot_publish_a_second_result() {
    let updates = AuthUpdates::new();
    let query = updates.begin();
    let authenticated = AuthStatus {
        state: AuthState::Authenticated,
        accounts: Vec::new(),
    };
    assert_eq!(
        updates.complete(query, authenticated.clone()),
        authenticated
    );
    assert_eq!(updates.complete(query, AuthStatus::UNKNOWN), authenticated);
    assert_eq!(updates.current(), authenticated);
}

#[test]
fn an_older_query_cannot_replace_a_completed_newer_query() {
    let updates = AuthUpdates::new();
    let older = updates.begin();
    let newer = updates.begin();
    let authenticated = AuthStatus {
        state: AuthState::Authenticated,
        accounts: Vec::new(),
    };

    assert_eq!(
        updates.complete(newer, authenticated.clone()),
        authenticated
    );
    assert_eq!(updates.complete(older, AuthStatus::UNKNOWN), authenticated);
    assert_eq!(updates.current(), authenticated);
}
