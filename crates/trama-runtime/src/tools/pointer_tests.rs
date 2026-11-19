use serde_json::{Map, Value, json};

use super::Pointer;

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(members) => members,
        other => panic!("{other} não é um objeto"),
    }
}

fn pointer(text: &str) -> Pointer {
    Pointer::parse(text).unwrap()
}

#[test]
fn a_pointer_reads_escaped_names_and_shows_them_escaped_again() {
    let parsed = pointer("/providers/a~1b/headers/x~0y");

    assert_eq!(parsed.names(), ["providers", "a/b", "headers", "x~y"]);
    assert_eq!(parsed.to_string(), "/providers/a~1b/headers/x~0y");
    assert!(pointer("").is_root());
    assert!(
        Pointer::parse("sandbox")
            .unwrap_err()
            .contains("start with `/`")
    );
    assert!(Pointer::parse("/a~2").unwrap_err().contains("`~`"));
    assert!(Pointer::parse("/a~").unwrap_err().contains("`~`"));
}

#[test]
fn get_walks_objects_and_lists() {
    let values = object(json!({ "agents": { "agy": { "args": ["acp", "--x"] } } }));

    assert_eq!(
        pointer("/agents/agy/args/1").get(&values),
        Some(&json!("--x"))
    );
    assert_eq!(pointer("/agents/agy/args/2").get(&values), None);
    assert_eq!(pointer("/agents/agy/args/01").get(&values), None);
    assert_eq!(pointer("/agents/agy/args/-").get(&values), None);
    assert_eq!(pointer("/agents/agy/args/0/x").get(&values), None);
    assert_eq!(pointer("/agents/nada").get(&values), None);
    assert_eq!(pointer("").get(&values), None);
}

#[test]
fn set_creates_the_missing_parents_and_turns_a_null_parent_into_an_object() {
    let mut values = object(json!({ "sandbox": null, "auto_resume": true }));

    pointer("/sandbox/enabled")
        .set(&mut values, json!(true))
        .unwrap();
    pointer("/compaction/jev/model")
        .set(&mut values, json!("jev-1"))
        .unwrap();
    pointer("/auto_resume")
        .set(&mut values, json!(null))
        .unwrap();

    assert_eq!(
        Value::Object(values),
        json!({
            "sandbox": { "enabled": true },
            "compaction": { "jev": { "model": "jev-1" } },
            "auto_resume": null,
        })
    );
}

#[test]
fn set_replaces_or_appends_a_list_item_and_refuses_what_it_cannot_reach() {
    let mut values = object(json!({ "agents": { "agy": { "args": ["acp"], "command": "agy" } } }));

    pointer("/agents/agy/args/0")
        .set(&mut values, json!("serve"))
        .unwrap();
    pointer("/agents/agy/args/1")
        .set(&mut values, json!("--a"))
        .unwrap();
    pointer("/agents/agy/args/-")
        .set(&mut values, json!("--b"))
        .unwrap();
    let past = pointer("/agents/agy/args/5").set(&mut values, json!("x"));
    let through_text = pointer("/agents/agy/command/x").set(&mut values, json!(1));
    let root = pointer("").set(&mut values, json!({}));

    assert_eq!(
        values["agents"]["agy"]["args"],
        json!(["serve", "--a", "--b"])
    );
    assert!(past.unwrap_err().contains("`/agents/agy/args`"));
    assert!(through_text.unwrap_err().contains("`/agents/agy/command`"));
    assert!(root.unwrap_err().contains("whole settings file"));
}

#[test]
fn set_goes_through_a_list_item_into_an_object() {
    let mut values = object(json!({ "a": [{ "b": 1 }, ["x"]] }));

    pointer("/a/0/c").set(&mut values, json!(2)).unwrap();
    pointer("/a/1/0").set(&mut values, json!("y")).unwrap();

    assert_eq!(
        Value::Object(values),
        json!({ "a": [{ "b": 1, "c": 2 }, ["y"]] })
    );
}

#[test]
fn unset_removes_an_existing_key_or_item_and_refuses_one_that_is_not_set() {
    let mut values = object(json!({
        "sandbox": { "enabled": true },
        "agents": { "agy": { "args": ["acp", "--x"] } },
        "model": "a/b",
    }));

    let removed = pointer("/sandbox/enabled").unset(&mut values).unwrap();
    let item = pointer("/agents/agy/args/0").unset(&mut values).unwrap();
    let model = pointer("/model").unset(&mut values).unwrap();
    let missing = pointer("/sandbox/enabled").unset(&mut values);
    let past = pointer("/agents/agy/args/3").unset(&mut values);
    let through = pointer("/agents/agy/args/0/x").unset(&mut values);
    let root = pointer("").unset(&mut values);

    assert_eq!(
        (removed, item, model),
        (json!(true), json!("acp"), json!("a/b"))
    );
    assert_eq!(
        Value::Object(values),
        json!({ "sandbox": {}, "agents": { "agy": { "args": ["--x"] } } })
    );
    for refused in [missing, past, through] {
        assert!(refused.unwrap_err().contains("is not set"));
    }
    assert!(root.unwrap_err().contains("whole settings file"));
}
