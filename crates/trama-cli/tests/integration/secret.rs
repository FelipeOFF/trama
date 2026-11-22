//! O `trama secret` de ponta a ponta (I51, I54, I55, I57): o cofre na instância de teste, com a
//! chave de cifra num arquivo, e nenhum valor na saída.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;

use common::{Cli, output, output_with_stdin, stderr, stdout};
use serde_json::{Value, json};
use trama_core::SystemClock;
use trama_db::Db;

const VALUE: &str = "ghp_valor_do_teste_42";

/// Se algum arquivo da instância traz `text` em claro.
fn instance_holds(cli: &Cli, text: &str) -> bool {
    fs::read_dir(cli.instance()).unwrap().any(|entry| {
        let bytes = fs::read(entry.unwrap().path()).unwrap_or_default();
        bytes
            .windows(text.len())
            .any(|window| window == text.as_bytes())
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_secret_set_from_stdin_is_listed_and_removed_without_its_value() {
    let cli = Cli::new();

    let set = output_with_stdin(
        cli.auth().args(["secret", "set", "GITHUB_TOKEN"]),
        &format!("{VALUE}\n"),
    )
    .await;
    let list = output(cli.auth().args(["secret", "list"])).await;

    assert_eq!(set.status.code(), Some(0), "{}", stderr(&set));
    assert_eq!(stdout(&set), "GITHUB_TOKEN: segredo guardado no cofre.\n");
    assert_eq!(list.status.code(), Some(0), "{}", stderr(&list));
    assert_eq!(stdout(&list), "GITHUB_TOKEN  guardado\n");
    for shown in [&set, &list] {
        assert!(!stdout(shown).contains(VALUE));
        assert!(!stderr(shown).contains(VALUE));
    }
    assert!(cli.instance().join("secrets.enc").is_file());
    assert!(!instance_holds(&cli, VALUE));

    let removed = output(cli.auth().args(["secret", "remove", "GITHUB_TOKEN"])).await;
    let again = output(cli.auth().args(["secret", "remove", "GITHUB_TOKEN"])).await;
    let empty = output(cli.auth().args(["secret", "list"])).await;

    assert_eq!(
        stdout(&removed),
        "GITHUB_TOKEN: segredo removido do cofre.\n"
    );
    assert_eq!(
        stdout(&again),
        "GITHUB_TOKEN: nenhum segredo guardado no cofre.\n"
    );
    assert_eq!(
        stdout(&empty),
        "nenhum segredo no cofre nem em `secrets` nas settings.\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_shows_the_reference_the_options_and_the_pending_secrets() {
    let cli = Cli::new();
    fs::create_dir_all(cli.instance()).unwrap();
    fs::write(
        cli.instance().join("settings.json"),
        json!({
            "secrets": {
                "GITHUB_TOKEN": { "description": "Token do GitHub", "workspaces": ["~/projeto"] },
                "PENDENTE": { "description": "Chave do Stripe", "redact": false }
            }
        })
        .to_string(),
    )
    .unwrap();

    let reference = output_with_stdin(
        cli.auth().args(["secret", "set", "GITHUB_TOKEN"]),
        "op://Dev/GitHub/token\n",
    )
    .await;
    output_with_stdin(cli.auth().args(["secret", "set", "AB"]), "valor-do-ab\n").await;
    let list = output(cli.auth().env("AB", "do-ambiente").args(["secret", "list"])).await;

    assert_eq!(reference.status.code(), Some(0), "{}", stderr(&reference));
    assert_eq!(
        stdout(&reference),
        "GITHUB_TOKEN: referência op://Dev/GitHub/token do 1Password guardada no cofre.\n"
    );
    assert_eq!(
        stdout(&list),
        "AB            guardado · o ambiente passa na frente\n\
         GITHUB_TOKEN  op://Dev/GitHub/token · liberado em ~/projeto — Token do GitHub\n\
         PENDENTE      pendente · sem redação — Chave do Stripe\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn setting_a_secret_that_the_environment_defines_warns_that_the_environment_wins() {
    let cli = Cli::new();

    let set = output_with_stdin(
        cli.auth()
            .env("TOKEN", "x")
            .args(["secret", "set", "TOKEN"]),
        "valor-guardado\n",
    )
    .await;

    assert_eq!(set.status.code(), Some(0), "{}", stderr(&set));
    assert!(
        stderr(&set).contains("a variável TOKEN do ambiente passa na frente do cofre"),
        "{}",
        stderr(&set)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bad_name_an_empty_value_or_a_broken_reference_is_a_usage_error() {
    let cli = Cli::new();

    let name = output(cli.auth().args(["secret", "set", "meu-token"])).await;
    let empty = output_with_stdin(cli.auth().args(["secret", "set", "TOKEN"]), "\n").await;
    let reference =
        output_with_stdin(cli.auth().args(["secret", "set", "TOKEN"]), "op://Dev\n").await;

    assert_eq!(name.status.code(), Some(2), "{}", stderr(&name));
    assert!(stderr(&name).contains("`meu-token`"), "{}", stderr(&name));
    assert_eq!(empty.status.code(), Some(2), "{}", stderr(&empty));
    assert!(stderr(&empty).contains("erro: o valor de TOKEN está vazio"));
    assert_eq!(reference.status.code(), Some(2), "{}", stderr(&reference));
    assert!(stderr(&reference).contains("op://cofre/item/campo"));
    assert!(!cli.instance().join("secrets.enc").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_env_file_is_imported_and_its_empty_variables_are_named() {
    let cli = Cli::new();
    let file = cli.project().join(".env");
    fs::write(
        &file,
        "# do projeto\nA_TOKEN=valor-a-123\nB_TOKEN='valor b'\nVAZIA=\n",
    )
    .unwrap();
    let single = cli.project().join("um.env");
    fs::write(&single, "UNICO=valor-unico\n").unwrap();
    let none = cli.project().join("nada.env");
    fs::write(&none, "# nada\n").unwrap();
    let broken = cli.project().join("quebrado.env");
    fs::write(&broken, "OK=1\nSEM_IGUAL\n").unwrap();

    let imported = output(cli.auth().args(["secret", "import", ".env"])).await;
    let one = output(cli.auth().args(["secret", "import", "um.env"])).await;
    let nothing = output(cli.auth().args(["secret", "import", "nada.env"])).await;
    let refused = output(cli.auth().args(["secret", "import", "quebrado.env"])).await;
    let missing = output(cli.auth().args(["secret", "import", "nao-existe.env"])).await;
    let list = output(cli.auth().args(["secret", "list"])).await;

    assert_eq!(imported.status.code(), Some(0), "{}", stderr(&imported));
    assert_eq!(
        stdout(&imported),
        "2 segredos guardados no cofre: A_TOKEN, B_TOKEN.\nsem valor, ficaram de fora: VAZIA.\n"
    );
    assert_eq!(stdout(&one), "1 segredo guardado no cofre: UNICO.\n");
    assert_eq!(
        stdout(&nothing),
        "nenhuma variável com valor em nada.env.\n"
    );
    assert_eq!(refused.status.code(), Some(2), "{}", stderr(&refused));
    assert!(
        stderr(&refused).contains("a linha 2 de quebrado.env não vale"),
        "{}",
        stderr(&refused)
    );
    assert_eq!(missing.status.code(), Some(1), "{}", stderr(&missing));
    assert_eq!(
        stdout(&list),
        "A_TOKEN  guardado\nB_TOKEN  guardado\nUNICO    guardado\n"
    );
    assert!(!instance_holds(&cli, "valor-a-123"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_vault_file_that_does_not_open_fails_with_the_reason() {
    let cli = Cli::new();
    fs::create_dir_all(cli.instance()).unwrap();
    fs::write(cli.instance().join("secrets.enc"), b"\x01quebrado").unwrap();

    let list = output(cli.auth().args(["secret", "list"])).await;

    assert_eq!(list.status.code(), Some(1), "{}", stderr(&list));
    assert!(
        stderr(&list).starts_with("erro: os segredos de "),
        "{}",
        stderr(&list)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn allow_releases_the_secret_for_the_workspace_of_the_current_directory() {
    let cli = Cli::new();
    let root = fs::canonicalize(cli.project()).unwrap();

    let outside = output(cli.auth().args(["secret", "allow", "GITHUB_TOKEN"])).await;
    let mut db = Db::open(&cli.instance().join("trama.db"), SystemClock).unwrap();
    db.open_workspace(&cli.project()).unwrap();
    let allowed = output(cli.auth().args(["secret", "allow", "GITHUB_TOKEN"])).await;

    assert_eq!(outside.status.code(), Some(2), "{}", stderr(&outside));
    assert_eq!(
        stderr(&outside),
        format!(
            "erro: {} não está num workspace; libere o segredo GITHUB_TOKEN de dentro do \
             workspace em que ele vale\n",
            root.display()
        )
    );
    assert_eq!(allowed.status.code(), Some(0), "{}", stderr(&allowed));
    assert_eq!(
        stdout(&allowed),
        format!(
            "GITHUB_TOKEN: segredo liberado para o workspace em {}.\n",
            root.display()
        )
    );
    let settings: Value =
        serde_json::from_slice(&fs::read(cli.instance().join("settings.json")).unwrap()).unwrap();
    assert_eq!(
        settings,
        json!({ "secrets": { "GITHUB_TOKEN": { "workspaces": [root.display().to_string()] } } })
    );
}
