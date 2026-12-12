use super::*;
use trama_core::Timestamp;

fn thread(_: u8) -> Writer {
    Writer::Thread(ThreadId::new())
}

#[test]
fn each_new_writer_takes_the_next_color_and_keeps_it() {
    let (a, b) = (thread(1), thread(2));
    let runs = vec![(0..2, a), (3..4, Writer::Person), (5..6, b), (8..9, a)];

    assert_eq!(assign_colors(&runs, 7), [0, 1, 2, 0]);
}

#[test]
fn a_new_writer_skips_the_color_of_the_run_right_above_or_below() {
    let (a, b, c) = (thread(1), thread(2), thread(3));
    // `c` would take the first color, `a`'s, which is right above it.
    let above = vec![(0..1, a), (2..3, b), (4..5, a), (5..6, c)];
    assert_eq!(assign_colors(&above, 2), [0, 1, 0, 1]);

    // And here `a`'s run is right below it.
    let below = vec![(0..1, a), (2..3, b), (4..5, c), (5..6, a)];
    assert_eq!(assign_colors(&below, 2), [0, 1, 1, 0]);
}

#[test]
fn runs_join_the_lines_of_the_same_writer_across_turns() {
    let id = ThreadId::new();
    let line = |turn: Option<trama_core::TurnId>| {
        Some(LineWriter {
            author: LineAuthor::Thread { thread: id, turn },
            title: None,
            at: Timestamp::from_millis(0),
        })
    };
    let lines = vec![
        line(None),
        line(Some(trama_core::TurnId::new())),
        None,
        line(None),
    ];

    assert_eq!(
        runs(&lines),
        [(0..2, Writer::Thread(id)), (3..4, Writer::Thread(id))]
    );
}
