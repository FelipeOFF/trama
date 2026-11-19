//! O freio contado rodada a rodada: quando avisa, quando encerra e o que zera a contagem.

use serde_json::json;

use super::{Call, RepeatGuard, Verdict};

fn read(path: &str) -> Call {
    Call {
        name: "read_file".to_owned(),
        input: json!({ "path": path }),
        edited: false,
    }
}

fn edit(edited: bool) -> Call {
    Call {
        name: "edit_file".to_owned(),
        input: json!({ "path": "a.txt" }),
        edited,
    }
}

fn rounds(guard: &mut RepeatGuard, rounds: &[&[Call]]) -> Vec<Verdict> {
    rounds.iter().map(|calls| guard.observe(calls)).collect()
}

fn warn() -> Verdict {
    Verdict::Warn {
        name: "read_file".to_owned(),
    }
}

fn stop() -> Verdict {
    Verdict::Stop {
        name: "read_file".to_owned(),
    }
}

#[test]
fn three_repeated_rounds_warn_and_two_more_without_an_edit_stop() {
    let mut guard = RepeatGuard::default();
    let same = [read("a.txt")];
    let other = [read("b.txt")];

    let verdicts = rounds(&mut guard, &[&same, &same, &same, &other, &other]);

    assert_eq!(
        verdicts,
        [
            Verdict::Continue,
            Verdict::Continue,
            warn(),
            Verdict::Continue,
            stop()
        ]
    );
}

#[test]
fn a_different_input_or_a_round_without_the_call_breaks_the_streak() {
    let mut guard = RepeatGuard::default();
    let same = [read("a.txt")];
    let both = [read("a.txt"), read("a.txt")];

    let verdicts = rounds(
        &mut guard,
        &[&same, &same, &[read("b.txt")], &same, &both, &same],
    );

    assert_eq!(verdicts[..5], vec![Verdict::Continue; 5]);
    assert_eq!(verdicts[5], warn());
}

#[test]
fn a_successful_edit_resets_the_count_and_the_warning() {
    let mut guard = RepeatGuard::default();
    let same = [read("a.txt")];
    let with_edit = [read("a.txt"), edit(true)];

    let before_warning = rounds(&mut guard, &[&same, &same, &with_edit, &same, &same]);
    let after_warning = rounds(&mut guard, &[&same, &with_edit, &same, &same]);

    assert_eq!(before_warning, vec![Verdict::Continue; 5]);
    assert_eq!(
        after_warning,
        [
            warn(),
            Verdict::Continue,
            Verdict::Continue,
            Verdict::Continue
        ]
    );
}

#[test]
fn a_failed_edit_is_not_a_change_on_disk() {
    let mut guard = RepeatGuard::default();
    let with_failed_edit = [read("a.txt"), edit(false)];

    let verdicts = rounds(
        &mut guard,
        &[&with_failed_edit, &with_failed_edit, &with_failed_edit],
    );

    assert_eq!(
        verdicts[2],
        Verdict::Warn {
            name: "read_file".to_owned()
        }
    );
}

#[test]
fn external_changes_reset_only_the_streak_before_the_warning() {
    let mut guard = RepeatGuard::default();
    let same = [read("a.txt")];
    assert_eq!(
        rounds(&mut guard, &[&same, &same]),
        vec![Verdict::Continue; 2]
    );
    guard.disk_changed();
    assert_eq!(
        rounds(&mut guard, &[&same, &same, &same]),
        [Verdict::Continue, Verdict::Continue, warn()]
    );
    guard.disk_changed();
    assert_eq!(
        rounds(&mut guard, &[&same, &same]),
        [Verdict::Continue, stop()]
    );
}
