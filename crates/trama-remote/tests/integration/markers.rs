//! O marcador de um valor redigido no `files/edit` e no `files/patch` (J38, J51): o cliente
//! restaura os bytes originais com as fontes remotas e os valores de `environments.<nome>.env`, e
//! um marcador sem correspondência falha sem gravar nada, com a dica de como o comando obtém o
//! valor.

use serde_json::{Value, json};

use crate::common::{Fixture, Remote};

const DOTENV_VALUE: &str = "valor-do-dotenv-123";
const ENV_VALUE: &str = "valor-do-ambiente-ghi";

async fn started(fixture: &Fixture) -> Remote {
    fixture.write(".env", &format!("API_TOKEN={DOTENV_VALUE}\n"));
    fixture.write(
        "config.txt",
        &format!("token={DOTENV_VALUE}\ndeploy={ENV_VALUE}\n"),
    );
    let mut params = fixture.params();
    params["env"] = json!({"DEPLOY_KEY": ENV_VALUE});
    params["redaction"] = json!({"vault_names": ["VAULT_SECRET"]});
    fixture.initialized(params).await
}

fn edit(path: &str, old: &str, new: &str) -> Value {
    json!({"path": path, "edits": [{"old_string": old, "new_string": new}]})
}

#[tokio::test]
async fn an_edit_keeps_the_values_the_markers_of_a_read_stand_for() {
    let fixture = Fixture::new();
    let mut remote = started(&fixture).await;
    let read = remote
        .tool("files/read", json!({"path": "config.txt"}))
        .await;
    assert!(
        read["content"]
            .as_str()
            .unwrap()
            .contains("token=[redacted:API_TOKEN]"),
        "{read}"
    );

    let result = remote
        .tool(
            "files/edit",
            edit(
                "config.txt",
                "token=[redacted:API_TOKEN]\ndeploy=[redacted:DEPLOY_KEY]",
                "deploy=[redacted:DEPLOY_KEY]\ntoken=[redacted:API_TOKEN]\nnovo=1",
            ),
        )
        .await;

    assert_eq!(result["is_error"], false, "{result}");
    assert_eq!(
        fixture.read("config.txt"),
        format!("deploy={ENV_VALUE}\ntoken={DOTENV_VALUE}\nnovo=1\n")
    );
}

#[tokio::test]
async fn a_patch_keeps_the_values_the_markers_stand_for() {
    let fixture = Fixture::new();
    let mut remote = started(&fixture).await;
    let patch = "*** Begin Patch\n*** Update File: config.txt\n@@\n-token=[redacted:API_TOKEN]\n\
                 +token=[redacted:API_TOKEN] # comentado\n deploy=[redacted:DEPLOY_KEY]\n*** End Patch";

    let result = remote.tool("files/patch", json!(patch)).await;

    assert_eq!(result["is_error"], false, "{result}");
    assert_eq!(
        fixture.read("config.txt"),
        format!("token={DOTENV_VALUE} # comentado\ndeploy={ENV_VALUE}\n")
    );
}

#[tokio::test]
async fn a_marker_without_a_match_fails_without_writing_and_says_how_a_command_gets_the_value() {
    let fixture = Fixture::new();
    let mut remote = started(&fixture).await;
    let cases = [
        ("[redacted:API_TOKEN]", "source"),
        ("[redacted:DEPLOY_KEY]", "$DEPLOY_KEY"),
        ("[redacted:VAULT_SECRET]", "vault"),
        ("[redacted:NOBODY_KNOWS]", "origin is unknown"),
    ];

    for (marker, hint) in cases {
        let new_file = remote
            .tool(
                "files/edit",
                edit("novo.txt", "", &format!("chave={marker}\n")),
            )
            .await;
        let patch =
            format!("*** Begin Patch\n*** Add File: outro.txt\n+chave={marker}\n*** End Patch");
        let patched = remote.tool("files/patch", json!(patch)).await;

        for result in [new_file, patched] {
            assert_eq!(result["is_error"], true, "{marker}: {result}");
            let content = result["content"].as_str().unwrap();
            assert!(content.contains("redacted value"), "{content}");
            assert!(content.contains(hint), "{hint} fora de {content}");
        }
    }
    assert!(!fixture.checkout().join("novo.txt").exists());
    assert!(!fixture.checkout().join("outro.txt").exists());
}

#[tokio::test]
async fn an_unknown_marker_in_the_new_text_of_an_existing_file_keeps_the_file() {
    let fixture = Fixture::new();
    let mut remote = started(&fixture).await;

    let result = remote
        .tool(
            "files/edit",
            edit(
                "config.txt",
                "token=[redacted:API_TOKEN]",
                "token=[redacted:API_TOKEN]\nde-novo=[redacted:CORE_SECRET]",
            ),
        )
        .await;

    assert_eq!(result["is_error"], true, "{result}");
    assert_eq!(
        fixture.read("config.txt"),
        format!("token={DOTENV_VALUE}\ndeploy={ENV_VALUE}\n")
    );
}
