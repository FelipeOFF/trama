//! As saídas longas de tool guardadas com a thread em páginas: o turno guarda as páginas de uma
//! tool call e recebe um handle `out_…`, e a thread lê cada página pelo handle.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

mod common;

use common::env;
use trama_core::TurnId;
use trama_db::{DbError, RetainedOutput};

fn pages(texts: &[&str]) -> Vec<String> {
    texts.iter().map(|text| (*text).to_owned()).collect()
}

#[test]
fn the_pages_of_a_retained_output_are_read_back_by_handle_in_the_thread() {
    let mut env = env();
    let (thread, turn) = env.streaming();

    let retained = env
        .db
        .retain_tool_output(turn.id, "toolu_1", &pages(&["um\n", "dois\n", "três\n"]))
        .unwrap();

    let handle = retained.handle.as_str();
    assert_eq!(retained.pages, 3);
    assert_eq!(handle.len(), "out_".len() + 12, "{handle}");
    assert!(handle.starts_with("out_"), "{handle}");
    assert!(
        handle[4..]
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
        "{handle}"
    );
    assert_eq!(
        env.db.tool_output(thread.id, handle).unwrap(),
        Some(retained.clone())
    );
    assert_eq!(
        env.db.tool_output_page(thread.id, handle, 1).unwrap(),
        Some("um\n".to_owned())
    );
    assert_eq!(
        env.db.tool_output_page(thread.id, handle, 3).unwrap(),
        Some("três\n".to_owned())
    );
    assert_eq!(env.db.tool_output_page(thread.id, handle, 0).unwrap(), None);
    assert_eq!(env.db.tool_output_page(thread.id, handle, 4).unwrap(), None);
}

#[test]
fn a_retained_output_belongs_to_its_thread_and_survives_a_reopen() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let (other, _) = env.streaming();
    let retained = env
        .db
        .retain_tool_output(turn.id, "toolu_1", &pages(&["a", "b"]))
        .unwrap();
    let again = env
        .db
        .retain_tool_output(turn.id, "toolu_2", &pages(&["c"]))
        .unwrap();

    env.reopen();

    assert_ne!(retained.handle, again.handle);
    assert_eq!(
        env.db.tool_output(thread.id, &again.handle).unwrap(),
        Some(RetainedOutput {
            handle: again.handle.clone(),
            pages: 1
        })
    );
    assert_eq!(
        env.db
            .tool_output_page(thread.id, &retained.handle, 2)
            .unwrap(),
        Some("b".to_owned())
    );
    assert_eq!(
        env.db.tool_output(other.id, &retained.handle).unwrap(),
        None
    );
    assert_eq!(
        env.db
            .tool_output_page(other.id, &retained.handle, 1)
            .unwrap(),
        None
    );
    assert_eq!(
        env.db.tool_output(thread.id, "out_000000000000").unwrap(),
        None
    );
}

#[test]
fn an_output_is_retained_only_for_a_turn_that_exists_and_with_some_page() {
    let mut env = env();
    let (_, turn) = env.streaming();

    let missing = env
        .db
        .retain_tool_output(TurnId::new(), "toolu_1", &pages(&["a"]))
        .unwrap_err();
    let empty = env
        .db
        .retain_tool_output(turn.id, "toolu_1", &[])
        .unwrap_err();

    assert!(
        matches!(
            missing,
            DbError::NotFound {
                entity: "turno",
                ..
            }
        ),
        "{missing:?}"
    );
    assert!(matches!(empty, DbError::EmptyToolOutput), "{empty:?}");
}
