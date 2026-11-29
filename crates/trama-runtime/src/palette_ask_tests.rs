use super::*;

fn command(id: &str) -> PaletteCommand {
    PaletteCommand {
        id: id.to_owned(),
        label: id.to_owned(),
        keybinding: None,
    }
}

#[test]
fn the_commands_line_keeps_the_known_ids_up_to_three() {
    let known = ["a::One", "a::Two", "a::Three", "a::Four"].map(command);

    let answer = parse(
        "Use them.\nCOMMANDS: `a::One`, b::Other, a::Two, a::One, a::Three, a::Four",
        &known,
    );

    assert_eq!(answer.text, "Use them.");
    assert_eq!(answer.commands, ["a::One", "a::Two", "a::Three"]);
}

#[test]
fn a_reply_without_the_commands_line_is_all_text() {
    let answer = parse("  Just text.  ", &[command("a::One")]);

    assert_eq!(answer.text, "Just text.");
    assert!(answer.commands.is_empty());
}
