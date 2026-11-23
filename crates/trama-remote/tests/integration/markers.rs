//! O marcador de um valor redigido no `files/edit` e no `files/patch` (J38, J51): o cliente
//! restaura os bytes originais com as fontes remotas e os valores de `environments.<nome>.env`, e
//! um marcador sem correspondência falha sem gravar nada, com a dica de como o comando obtém o
//! valor. Um nome com valores diferentes no mesmo arquivo não prende a edição à ordem dele (J55).

use serde_json::{Value, json};

use crate::common::{Fixture, Remote};

const DOTENV_VALUE: &str = "valor-do-dotenv-123";
const ENV_VALUE: &str = "valor-do-ambiente-ghi";
/// O valor de `API_TOKEN` no `.env.prod` dos testes de valores por ambiente.
const PROD_VALUE: &str = "valor-de-producao-456";

/// O cliente com o `API_TOKEN` de cada ambiente numa seção do `flavors.env`.
async fn per_environment(fixture: &Fixture) -> Remote {
    fixture.write(".env.prod", &format!("API_TOKEN={PROD_VALUE}\n"));
    fixture.write("flavors.env", &flavors());
    started(fixture).await
}

fn flavors() -> String {
    format!("# dev\nAPI_TOKEN={DOTENV_VALUE}\n# prod\nAPI_TOKEN={PROD_VALUE}\n")
}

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

#[tokio::test]
async fn an_edit_with_the_context_of_the_second_occurrence_keeps_its_value() {
    let fixture = Fixture::new();
    let mut remote = per_environment(&fixture).await;

    let result = remote
        .tool(
            "files/edit",
            edit(
                "flavors.env",
                "# prod\nAPI_TOKEN=[redacted:API_TOKEN]\n",
                "# prod\nAPI_TOKEN=[redacted:API_TOKEN]\nDEBUG=0\n",
            ),
        )
        .await;

    assert_eq!(result["is_error"], false, "{result}");
    assert_eq!(
        fixture.read("flavors.env"),
        format!("{}DEBUG=0\n", flavors())
    );
}

#[tokio::test]
async fn each_chunk_of_a_patch_finds_the_occurrence_its_context_points_to() {
    let fixture = Fixture::new();
    let mut remote = per_environment(&fixture).await;
    let patch = "*** Begin Patch\n*** Update File: flavors.env\n # dev\n\
                 -API_TOKEN=[redacted:API_TOKEN]\n+API_TOKEN=[redacted:API_TOKEN] # dev\n@@ # prod\n\
                 -API_TOKEN=[redacted:API_TOKEN]\n+API_TOKEN=[redacted:API_TOKEN] # prod\n*** End Patch";

    let result = remote.tool("files/patch", json!(patch)).await;

    assert_eq!(result["is_error"], false, "{result}");
    assert_eq!(
        fixture.read("flavors.env"),
        format!("# dev\nAPI_TOKEN={DOTENV_VALUE} # dev\n# prod\nAPI_TOKEN={PROD_VALUE} # prod\n")
    );
}

#[tokio::test]
async fn a_snippet_that_matches_at_more_than_one_position_fails_without_writing() {
    let fixture = Fixture::new();
    let mut remote = per_environment(&fixture).await;
    let edited = remote
        .tool(
            "files/edit",
            edit(
                "flavors.env",
                "API_TOKEN=[redacted:API_TOKEN]\n",
                "API_TOKEN=[redacted:API_TOKEN] # x\n",
            ),
        )
        .await;
    let patch = "*** Begin Patch\n*** Update File: flavors.env\n-API_TOKEN=[redacted:API_TOKEN]\n\
                 +API_TOKEN=[redacted:API_TOKEN] # x\n*** End Patch";
    let patched = remote.tool("files/patch", json!(patch)).await;

    for result in [edited, patched] {
        assert_eq!(result["is_error"], true, "{result}");
        let content = result["content"].as_str().unwrap();
        assert!(content.contains("matches 2 places"), "{content}");
    }
    assert_eq!(fixture.read("flavors.env"), flavors());
}
