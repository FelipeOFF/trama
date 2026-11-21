use serde_json::json;

use super::*;

#[test]
fn percorre_os_handlers_de_cada_grupo_na_ordem_do_arquivo_sem_o_que_sai_do_schema() {
    let mut block = json!({
        "PreToolUse": [
            {"matcher": "Bash", "hooks": [{"type": "command", "command": "a"}, "solto"]},
            {"hooks": {"type": "command"}},
            "grupo solto",
        ],
        "Stop": [{"hooks": [{"type": "http", "url": "http://b"}]}],
        "SessionEnd": {"hooks": []},
    });
    let seen: Vec<(String, Value)> = handlers(&block)
        .map(|(event, handler)| (event.clone(), Value::Object(handler.clone())))
        .collect();
    assert_eq!(
        seen,
        vec![
            (
                "PreToolUse".to_owned(),
                json!({"type": "command", "command": "a"})
            ),
            (
                "Stop".to_owned(),
                json!({"type": "http", "url": "http://b"})
            ),
        ]
    );
    for handler in handlers_mut(&mut block) {
        handler.insert("seen".to_owned(), Value::Bool(true));
    }
    assert_eq!(block["PreToolUse"][0]["hooks"][0]["seen"], true);
    assert_eq!(block["PreToolUse"][0]["hooks"][1], "solto");
    assert_eq!(block["Stop"][0]["hooks"][0]["seen"], true);
    assert!(handlers(&json!(["não é um objeto"])).next().is_none());
}
