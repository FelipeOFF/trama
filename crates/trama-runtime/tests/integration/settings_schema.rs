//! O schema das settings (H44, H46): cada arquivo de settings é conferido ao ser lido contra o
//! `settings.schema.json` publicado, e o `docs/settings.md` documenta o que o schema descreve.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{Env, TestServer};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use trama_core::WorkspaceId;
use trama_runtime::{
    RuntimeError, SETTINGS_SCHEMA, Settings, SettingsError, SettingsSchema, SettingsScope,
};

fn write(file: &Path, settings: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, settings.to_string()).unwrap();
}

fn workspace_file(env: &Env) -> PathBuf {
    env.project().join(".trama").join("settings.json")
}

async fn workspace(env: &Env) -> WorkspaceId {
    env.runtime
        .open_workspace(env.project())
        .await
        .unwrap()
        .opened
        .workspace
        .id
}

/// A raiz do repositório, onde ficam o schema publicado e a documentação.
fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(members) => members,
        other => panic!("{other} não é um objeto"),
    }
}

/// A chave, o arquivo e a mensagem de um problema das settings.
fn invalid(error: &SettingsError) -> (&str, Option<&Path>, &str) {
    match error {
        SettingsError::Invalid { key, file, message } => (key, file.as_deref(), message),
        other => panic!("não é um valor inválido: {other:?}"),
    }
}

async fn refused(env: &Env, workspace: WorkspaceId) -> SettingsError {
    match env.runtime.settings(workspace).await {
        Err(RuntimeError::Settings(error)) => error,
        other => panic!("as settings foram aceitas: {other:?}"),
    }
}

#[tokio::test]
async fn a_key_the_schema_does_not_describe_refuses_the_file_with_the_key_and_the_file() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let workspace = workspace(&env).await;
    let instance = env.runtime.instance().settings();

    for (settings, key, accepted) in [
        (
            json!({ "modelo": "anthropic/x" }),
            "modelo",
            "a chave não existe; as que valem são `$schema`, `agents`, `allowedHttpHookUrls`, \
             `auto_resume`",
        ),
        (
            json!({ "sandbox": { "enabled": true, "paths": ["/tmp"] } }),
            "sandbox",
            "a chave `paths` não existe; as que valem são `enabled`",
        ),
        (
            json!({ "compaction": { "jev": { "keepThreshold": 0.4 } } }),
            "compaction.jev",
            "a chave `keepThreshold` não existe; as que valem são `keep_threshold`",
        ),
        (
            json!({ "agents": { "agy": { "command": "agy", "argv": [] } } }),
            "agents.agy",
            "a chave `argv` não existe; as que valem são `args`, `command`, `enabled`, `env`",
        ),
    ] {
        write(&instance, &settings);

        let error = refused(&env, workspace).await;

        let (found, file, message) = invalid(&error);
        assert_eq!(found, key);
        assert_eq!(file, Some(instance.as_path()));
        assert!(message.contains(accepted), "{message}");
        assert!(error.to_string().contains(&format!("`{key}`")), "{error}");
        assert!(error.to_string().contains(&instance.display().to_string()));
    }
}

#[tokio::test]
async fn a_value_outside_the_schema_refuses_the_file_with_the_key_and_what_it_takes() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let workspace = workspace(&env).await;
    let file = workspace_file(&env);
    assert!(file.ends_with(".trama/settings.json"));

    for (settings, key, takes) in [
        (
            json!({ "auto_resume": "sim" }),
            "auto_resume",
            "true ou false",
        ),
        (
            json!({ "compaction": { "method": "rapido" } }),
            "compaction.method",
            "`reference` ou `jev`",
        ),
        (
            json!({ "terminal": { "max_timeout_ms": -1 } }),
            "terminal.max_timeout_ms",
            "no mínimo 0",
        ),
        (
            json!({ "terminal": { "max_timeout_ms": 1.5 } }),
            "terminal.max_timeout_ms",
            "um número inteiro",
        ),
        (
            json!({ "agents": { "agy": { "command": "agy", "args": ["acp", 2] } } }),
            "agents.agy.args.1",
            "um texto",
        ),
        (
            json!({ "providers": { "local": { "headers": { "x": 1 } } } }),
            "providers.local.headers.x",
            "um texto",
        ),
        (json!({ "providers": [] }), "providers", "um objeto"),
        (
            json!({ "compaction": { "jev": { "keep_threshold": "alto" } } }),
            "compaction.jev.keep_threshold",
            "um número",
        ),
        (
            json!({ "agents": { "agy": { "command": "agy", "args": "acp" } } }),
            "agents.agy.args",
            "uma lista",
        ),
        (
            json!({ "compaction": { "jev": { "timeout_secs": -1 } } }),
            "compaction.jev.timeout_secs",
            "no mínimo 0",
        ),
        (
            json!({ "compaction": { "soft_max_bytes": 65_537 } }),
            "compaction.soft_max_bytes",
            "no máximo 65536",
        ),
        (
            json!({ "compaction": { "subagent_soft_max_bytes": 128_001 } }),
            "compaction.subagent_soft_max_bytes",
            "no máximo 128000",
        ),
    ] {
        write(&file, &settings);

        let error = refused(&env, workspace).await;

        let (found, from, message) = invalid(&error);
        assert_eq!(found, key);
        assert!(from.unwrap().ends_with(".trama/settings.json"), "{from:?}");
        assert!(message.contains(takes), "{key}: {message}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn api_preset_or_headers_in_a_provider_of_the_m3a_refuse_the_file_with_the_key_and_the_file()
{
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let workspace = workspace(&env).await;
    let file = workspace_file(&env);

    for (providers, key) in [
        (
            json!({ "anthropic": { "preset": "ollama" } }),
            "providers.anthropic.preset",
        ),
        (
            json!({ "openai": { "api": "responses", "base_url": "http://localhost:1" } }),
            "providers.openai.api",
        ),
        (
            json!({ "copilot": { "headers": { "x-equipe": "trama" } } }),
            "providers.copilot.headers",
        ),
    ] {
        write(&file, &json!({ "providers": providers }));

        let error = refused(&env, workspace).await;
        let check = env.runtime.check_settings(Some(workspace)).await.unwrap();

        let (found, from, message) = invalid(&error);
        assert_eq!(found, key);
        assert!(from.unwrap().ends_with(".trama/settings.json"), "{from:?}");
        assert!(message.contains("provider custom"), "{key}: {message}");
        assert!(
            matches!(
                &check.problems[..],
                [problem @ RuntimeError::Settings(SettingsError::Invalid { key: found, .. })]
                if found == key && problem.is_usage()
            ),
            "{:?}",
            check.problems
        );
    }

    write(
        &file,
        &json!({
            "providers": {
                "anthropic": { "preset": null, "headers": null, "base_url": server.base_url() },
                "local": { "preset": "ollama", "headers": { "x-equipe": "trama" } },
            },
        }),
    );
    let accepted = env.runtime.settings(workspace).await;
    assert!(accepted.is_ok(), "{accepted:?}");
}

#[tokio::test]
async fn the_settings_files_may_declare_the_schema_and_null_anywhere() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let workspace = workspace(&env).await;
    let schema = "https://raw.githubusercontent.com/FelipeOFF/trama/main/settings.schema.json";
    write(
        &env.runtime.instance().settings(),
        &json!({ "$schema": schema, "compaction": { "jev": { "model": "a", "url": "u" } } }),
    );
    write(
        &workspace_file(&env),
        &json!({
            "$schema": "../settings.schema.json",
            "compaction": { "jev": { "model": null } },
            "providers": { "local": { "preset": "ollama", "headers": null } },
            "agents": { "agy": null },
        }),
    );

    let settings = env.runtime.settings(workspace).await.unwrap();

    assert_eq!(
        settings.get::<Value>("compaction.jev").unwrap(),
        Some(json!({ "url": "u" }))
    );
    assert_eq!(
        settings.get::<Value>("providers.local").unwrap(),
        Some(json!({ "preset": "ollama" }))
    );
    assert!(settings.keys("agents").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_check_points_every_problem_of_both_files_before_reading_the_merged_settings() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let workspace = workspace(&env).await;
    let instance = env.runtime.instance().settings();
    write(
        &instance,
        &json!({ "auto_resume": 1, "model": "nao-existe/x", "sandbox": { "on": true } }),
    );
    write(
        &workspace_file(&env),
        &json!({ "terminal": { "max_timeout_ms": "1s" } }),
    );

    let check = env.runtime.check_settings(Some(workspace)).await.unwrap();

    assert_eq!(check.files.len(), 2);
    assert_eq!(check.files[0], instance);
    assert!(check.files[1].ends_with(".trama/settings.json"));
    let keys: Vec<&str> = check
        .problems
        .iter()
        .map(|problem| match problem {
            RuntimeError::Settings(error) => invalid(error).0,
            other => panic!("não é um problema das settings: {other:?}"),
        })
        .collect();
    assert_eq!(keys, ["auto_resume", "sandbox", "terminal.max_timeout_ms"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_check_reads_the_merged_settings_as_a_turn_would_once_the_files_hold() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let workspace = workspace(&env).await;
    write(
        &env.runtime.instance().settings(),
        &json!({
            "model": "agy/modelo",
            "providers": {
                "sem-api": { "base_url": "http://localhost:1" },
                "local": { "preset": "ollama" },
            },
            "agents": { "agy": { "args": ["acp"] }, "outro": { "command": "outro" } },
        }),
    );
    write(
        &workspace_file(&env),
        &json!({ "agents": { "agy": { "command": " " } } }),
    );

    let check = env.runtime.check_settings(Some(workspace)).await.unwrap();

    let problems: Vec<String> = check.problems.iter().map(ToString::to_string).collect();
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems[0].contains("`agents.agy`"), "{}", problems[0]);
    assert!(
        problems[0].contains("o `command` precisa dizer"),
        "{}",
        problems[0]
    );
    assert!(
        problems[1].contains("`providers.sem-api`"),
        "{}",
        problems[1]
    );
    assert!(check.problems.iter().all(RuntimeError::is_usage));

    write(
        &env.runtime.instance().settings(),
        &json!({ "model": "nao-existe/x", "auto_resume": false }),
    );
    write(&workspace_file(&env), &json!({}));
    let unknown = env.runtime.check_settings(Some(workspace)).await.unwrap();
    assert!(
        matches!(&unknown.problems[..], [RuntimeError::UnknownProvider { provider }] if provider == "nao-existe"),
        "{:?}",
        unknown.problems
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_jev_timeout_that_fits_no_duration_is_refused_as_usage_with_the_key_and_the_file() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let workspace = workspace(&env).await;
    let instance = env.runtime.instance().settings();
    // O schema aceita o número; quem o lê recusa o que estouraria o `Duration::from_secs_f64`.
    write(
        &instance,
        &json!({ "compaction": { "jev": { "timeout_secs": 1e30 } } }),
    );

    let check = env.runtime.check_settings(Some(workspace)).await.unwrap();

    assert!(
        matches!(
            &check.problems[..],
            [RuntimeError::Settings(SettingsError::Invalid { key, file, message })]
            if key == "compaction.jev.timeout_secs"
                && file.as_deref() == Some(instance.as_path())
                && message.contains("segundos")
        ),
        "{:?}",
        check.problems
    );
    assert!(check.problems.iter().all(RuntimeError::is_usage));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_problems_of_the_merged_readers_point_to_the_file_that_defines_the_key() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let workspace = workspace(&env).await;
    let instance = env.runtime.instance().settings();
    write(
        &instance,
        &json!({
            "providers": { "sem-api": { "base_url": "http://localhost:1" } },
            "agents": { "agy": { "args": ["acp"] } },
        }),
    );
    write(
        &workspace_file(&env),
        &json!({ "agents": { "agy": { "command": " " } } }),
    );

    let check = env.runtime.check_settings(Some(workspace)).await.unwrap();

    // O runtime guarda a raiz do workspace canonicalizada.
    let workspace_file = fs::canonicalize(workspace_file(&env)).unwrap();
    let files: Vec<Option<&Path>> = check
        .problems
        .iter()
        .map(|problem| match problem {
            RuntimeError::Settings(SettingsError::Invalid { file, .. }) => file.as_deref(),
            other => panic!("não é um valor inválido: {other:?}"),
        })
        .collect();
    assert_eq!(
        files,
        [Some(instance.as_path()), Some(workspace_file.as_path())],
        "{:?}",
        check.problems
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_workspace_the_check_reads_only_the_instance_file_and_a_valid_one_has_no_problem()
{
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    write(
        &env.runtime.instance().settings(),
        &json!({ "auto_resume": false }),
    );

    let check = env.runtime.check_settings(None).await.unwrap();
    fs::remove_file(env.runtime.instance().settings()).unwrap();
    fs::create_dir(env.runtime.instance().settings()).unwrap();
    let unreadable = env.runtime.check_settings(None).await;

    assert_eq!(check.files, [env.runtime.instance().settings()]);
    assert!(check.problems.is_empty(), "{:?}", check.problems);
    assert!(
        matches!(
            &unreadable,
            Err(RuntimeError::Settings(SettingsError::Read { .. }))
        ),
        "{unreadable:?}"
    );
}

/// Um schema com uma chave só da instância, como as de aparência que vêm depois do M4.
fn schema_with_an_instance_key() -> SettingsSchema {
    SettingsSchema::parse(json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "appearance": {
                "type": ["object", "null"],
                "x-scope": "instance",
                "additionalProperties": false,
                "properties": { "mode": { "enum": ["light", "dark", null] } },
            },
            "model": { "type": ["string", "null"], "x-scope": "instance_and_workspace" },
        },
    }))
    .unwrap()
}

#[test]
fn a_key_only_of_the_instance_is_refused_in_the_workspace_file_with_the_key_and_the_file() {
    let schema = schema_with_an_instance_key();
    let values = object(json!({ "appearance": { "mode": "dark" }, "model": "a/b" }));
    let workspace = Path::new("/projeto/.trama/settings.json");
    let instance = Path::new("/instancia/settings.json");

    let problems = schema.check(&values, SettingsScope::Workspace, workspace);

    assert_eq!(problems.len(), 1, "{problems:?}");
    let (key, file, message) = invalid(&problems[0]);
    assert_eq!(key, "appearance");
    assert_eq!(file, Some(workspace));
    assert!(
        message.contains("só vale nas settings da instância"),
        "{message}"
    );
    assert!(
        schema
            .check(&values, SettingsScope::Instance, instance)
            .is_empty()
    );
}

#[test]
fn the_check_of_a_file_points_every_problem() {
    let schema = SettingsSchema::trama().unwrap();
    let values = object(json!({
        "modelo": "a/b",
        "auto_resume": 1,
        "compaction": { "method": "jev", "jev": { "url": 2, "nada": 1 } },
    }));

    let problems = schema.check(&values, SettingsScope::Instance, Path::new("settings.json"));

    let mut keys: Vec<&str> = problems.iter().map(|error| invalid(error).0).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "auto_resume",
            "compaction.jev",
            "compaction.jev.url",
            "modelo"
        ]
    );
}

#[test]
fn the_check_of_a_file_on_disk_points_every_problem_and_a_missing_file_has_none() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    write(
        &file,
        &json!({ "auto_resume": 1, "sandbox": { "on": true } }),
    );

    let problems = Settings::check_file(&file, SettingsScope::Workspace).unwrap();
    fs::write(&file, "{ \"model\": ").unwrap();
    let malformed = Settings::check_file(&file, SettingsScope::Instance).unwrap();
    let missing = Settings::check_file(&dir.path().join("nada.json"), SettingsScope::Instance);
    let unreadable = Settings::check_file(dir.path(), SettingsScope::Instance);

    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(
        matches!(&malformed[..], [SettingsError::Malformed { path, .. }] if *path == file),
        "{malformed:?}"
    );
    assert!(missing.unwrap().is_empty());
    assert!(
        matches!(unreadable, Err(SettingsError::Read { .. })),
        "{unreadable:?}"
    );
}

#[test]
fn a_schema_the_trama_cannot_check_as_published_is_refused() {
    for (schema, reason) in [
        (
            json!({ "type": "object", "additionalProperties": false, "oneOf": [] }),
            "`oneOf`",
        ),
        (
            json!({ "type": "object", "properties": {} }),
            "`additionalProperties`",
        ),
        (
            json!({ "type": "object", "additionalProperties": { "$ref": "#/$defs/nada" } }),
            "`$defs`",
        ),
        (
            json!({
                "type": "object",
                "additionalProperties": { "$ref": "#/$defs/a" },
                "$defs": { "a": { "$ref": "#/$defs/b" }, "b": { "type": "string" } },
            }),
            "aponta outra",
        ),
        (
            json!({
                "type": "object",
                "additionalProperties": { "$ref": "#/$defs/b", "type": "string" },
                "$defs": { "b": { "type": "string" } },
            }),
            "`$ref`",
        ),
        (
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": { "a": { "type": "texto" } },
            }),
            "#/properties/a/type",
        ),
        (
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": { "a": { "x-scope": "everywhere" } },
            }),
            "x-scope",
        ),
        (
            json!({ "type": "object", "additionalProperties": false, "$defs": [] }),
            "`$defs`",
        ),
        (
            json!({ "type": "object", "additionalProperties": false, "properties": [] }),
            "properties",
        ),
        (
            json!({ "type": "object", "additionalProperties": 3 }),
            "additionalProperties",
        ),
        (
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": { "a": { "type": "string", "pattern": "a(" } },
            }),
            "#/properties/a/pattern",
        ),
        (
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": { "a": { "type": "string", "format": "email" } },
            }),
            "#/properties/a/format",
        ),
        (
            json!({ "type": "object", "additionalProperties": false, "required": [1] }),
            "#/required",
        ),
    ] {
        let error = SettingsSchema::parse(schema.clone()).unwrap_err();

        assert!(matches!(error, SettingsError::Schema { .. }), "{error:?}");
        assert!(error.to_string().contains(reason), "{schema}: {error}");
    }
}

#[test]
fn the_published_schema_is_the_one_the_trama_checks_with() {
    let published = fs::read_to_string(repository().join("settings.schema.json")).unwrap();
    let published: Value = serde_json::from_str(&published).unwrap();

    let trama = SettingsSchema::trama().unwrap();

    assert_eq!(trama.json(), &published);
    assert_eq!(
        serde_json::from_str::<Value>(SETTINGS_SCHEMA).unwrap(),
        published
    );
    assert_eq!(
        SettingsSchema::parse(published.clone()).unwrap().json(),
        &published
    );
}

/// Cada membro de um objeto do schema, com o caminho até ele, o schema dele e se ele é uma
/// propriedade nomeada, que diz o próprio efeito, ou uma entrada de um mapa, com o nome `id`, que os
/// mapas com `propertyNames` aceitam.
fn members(schema: &Value) -> Vec<(String, Value, bool)> {
    fn walk(schema: &Value, node: &Value, key: &str, found: &mut Vec<(String, Value, bool)>) {
        let node = resolve(schema, node);
        let properties = node["properties"].as_object().into_iter().flatten();
        let named = properties.map(|(name, child)| (name.clone(), child.clone(), true));
        let extra = node["additionalProperties"]
            .is_object()
            .then(|| ("id".to_owned(), node["additionalProperties"].clone(), false));
        for (name, child, named) in named.chain(extra) {
            let key = if key.is_empty() {
                name
            } else {
                format!("{key}.{name}")
            };
            found.push((key.clone(), child.clone(), named));
            walk(schema, &child, &key, found);
        }
    }
    let mut found = Vec::new();
    walk(schema, schema, "", &mut found);
    found
}

fn resolve<'a>(schema: &'a Value, node: &'a Value) -> &'a Value {
    node["$ref"]
        .as_str()
        .and_then(|reference| reference.strip_prefix("#/$defs/"))
        .map_or(node, |name| &schema["$defs"][name])
}

#[test]
fn every_key_of_the_schema_takes_null_has_an_effect_and_a_scope() {
    let schema = SettingsSchema::trama().unwrap().json();
    let file = Path::new("settings.json");

    let all = members(schema);
    for (key, node, named) in &all {
        let path: Vec<&str> = key.split('.').collect();
        let mut nulled = json!(null);
        for (depth, name) in path.iter().enumerate().rev() {
            // As chaves obrigatórias do objeto também vão, com `null`, para a falta delas não
            // esconder a conferência do `null` da chave.
            let parent = if depth == 0 {
                schema
            } else {
                let above = path[..depth].join(".");
                &all.iter().find(|(key, ..)| *key == above).unwrap().1
            };
            let mut level: Map<String, Value> = resolve(schema, parent)["required"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|required| (required.to_owned(), Value::Null))
                .collect();
            level.insert((*name).to_owned(), nulled);
            nulled = Value::Object(level);
        }
        // Uma chave dentro de uma só da instância, em qualquer nível, também só vale na instância.
        let instance_only = all.iter().any(|(above, node, _)| {
            (key == above || key.starts_with(&format!("{above}.")))
                && (node["x-scope"] == "instance" || resolve(schema, node)["x-scope"] == "instance")
        });
        let scope = if instance_only {
            SettingsScope::Instance
        } else {
            SettingsScope::Workspace
        };
        let problems = SettingsSchema::trama()
            .unwrap()
            .check(&object(nulled), scope, file);
        assert!(problems.is_empty(), "`{key}` não aceita null: {problems:?}");
        let described =
            node["description"].is_string() || resolve(schema, node)["description"].is_string();
        assert!(described || !named, "`{key}` não diz o efeito");
    }
    for (key, node) in schema["properties"].as_object().unwrap() {
        assert!(node["x-scope"].is_string(), "`{key}` não diz o escopo");
    }
}

/// Uma linha da tabela de chaves da documentação para cada chave do schema.
fn table(schema: &Value) -> String {
    let mut rows = vec![
        "| Chave | Tipo | Padrão | Escopo | Efeito |".to_owned(),
        "|---|---|---|---|---|".to_owned(),
    ];
    let mut names: Vec<&String> = schema["properties"].as_object().unwrap().keys().collect();
    names.sort_unstable();
    for name in names {
        row(schema, &schema["properties"][name], name, "", &mut rows);
    }
    rows.join("\n")
}

fn row(schema: &Value, node: &Value, key: &str, scope: &str, rows: &mut Vec<String>) {
    let target = resolve(schema, node);
    let annotation = |name: &str| node.get(name).or_else(|| target.get(name));
    let scope = annotation("x-scope")
        .and_then(Value::as_str)
        .unwrap_or(scope);
    let default = match (annotation("default"), annotation("x-default")) {
        (Some(value), _) => format!("`{value}`"),
        (None, Some(text)) => text.as_str().unwrap().to_owned(),
        (None, None) => "—".to_owned(),
    };
    let scope_name = match scope {
        "instance" => "instância",
        "workspace" => "workspace",
        _ => "instância e workspace",
    };
    let cells = [
        format!("`{key}`"),
        type_name(schema, target),
        default,
        scope_name.to_owned(),
        annotation("description")
            .and_then(Value::as_str)
            .unwrap()
            .to_owned(),
    ];
    let cells: Vec<String> = cells.iter().map(|cell| cell.replace('|', "\\|")).collect();
    rows.push(format!("| {} |", cells.join(" | ")));
    let mut names: Vec<&String> = target["properties"]
        .as_object()
        .into_iter()
        .flat_map(|properties| properties.keys())
        .collect();
    names.sort_unstable();
    for name in names {
        let child = &target["properties"][name];
        row(schema, child, &format!("{key}.{name}"), scope, rows);
    }
    let extra = &target["additionalProperties"];
    if resolve(schema, extra)["properties"].is_object() {
        let entry = format!("{key}.<{}>", target["x-key"].as_str().unwrap());
        row(schema, extra, &entry, scope, rows);
    }
}

fn type_name(schema: &Value, node: &Value) -> String {
    if let Some(values) = node["enum"].as_array() {
        let names: Vec<String> = values
            .iter()
            .filter(|value| !value.is_null())
            .map(|value| match value.as_str() {
                Some(text) => format!("`{text}`"),
                None => format!("`{value}`"),
            })
            .collect();
        return names.join(" | ");
    }
    let types = match &node["type"] {
        Value::Array(types) => types.clone(),
        single => vec![single.clone()],
    };
    let names: Vec<String> = types
        .iter()
        .filter_map(Value::as_str)
        .filter(|name| *name != "null")
        .map(|name| match name {
            "boolean" => "bool".to_owned(),
            "integer" => "inteiro".to_owned(),
            "number" => "número".to_owned(),
            "string" => "texto".to_owned(),
            "array" => format!(
                "lista de {}",
                type_name(schema, resolve(schema, &node["items"]))
            ),
            "object" => match &node["additionalProperties"] {
                Value::Object(_) => format!(
                    "objeto: `<{}>` → {}",
                    node["x-key"].as_str().unwrap(),
                    type_name(schema, resolve(schema, &node["additionalProperties"]))
                ),
                _ => "objeto".to_owned(),
            },
            other => panic!("tipo `{other}` sem nome na documentação"),
        })
        .collect();
    let bounds = match (node["minimum"].as_f64(), node["maximum"].as_f64()) {
        (Some(minimum), Some(maximum)) => format!(" de {minimum} a {maximum}"),
        (Some(minimum), None) => format!(" ≥ {minimum}"),
        (None, Some(maximum)) => format!(" ≤ {maximum}"),
        (None, None) => String::new(),
    };
    format!("{}{bounds}", names.join(" ou "))
}

const START: &str = "<!-- chaves:início -->";
const END: &str = "<!-- chaves:fim -->";

#[test]
fn the_documentation_lists_every_key_of_the_schema_as_the_schema_describes_it() {
    let docs = fs::read_to_string(repository().join("docs/settings.md")).unwrap();
    let (_, after) = docs
        .split_once(START)
        .expect("o docs/settings.md não tem a tabela");
    let (documented, _) = after.split_once(END).unwrap();

    let generated = table(SettingsSchema::trama().unwrap().json());

    assert_eq!(
        documented.trim(),
        generated,
        "a tabela de docs/settings.md não bate com o settings.schema.json; a tabela certa é:\n\n\
         {generated}\n"
    );
}

#[test]
fn the_examples_of_the_documentation_follow_the_schema() {
    let docs = fs::read_to_string(repository().join("docs/settings.md")).unwrap();
    let examples: Vec<&str> = docs
        .split("```json")
        .skip(1)
        .map(|block| block.split_once("```").unwrap().0)
        .collect();
    let schema = SettingsSchema::trama().unwrap();

    assert!(!examples.is_empty());
    for example in examples {
        let values = object(serde_json::from_str(example).unwrap());
        let problems = schema.check(&values, SettingsScope::Workspace, Path::new("exemplo"));
        assert!(problems.is_empty(), "{example}: {problems:?}");
    }
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "a chave `terminal.idle_ms` não está no settings.schema.json")]
fn reading_a_key_the_schema_does_not_describe_stops_a_debug_build() {
    let _ = Settings::default().get::<u64>("terminal.idle_ms");
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "a chave `compaction.jev.goal` não está no settings.schema.json")]
fn reading_a_field_the_schema_does_not_describe_stops_a_debug_build() {
    #[derive(Debug, Deserialize)]
    #[allow(dead_code, reason = "Só os nomes dos campos importam ao teste.")]
    struct Jev {
        model: Option<String>,
        goal: Option<String>,
    }

    let _ = Settings::default().get::<Jev>("compaction.jev");
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(
    expected = "o valor `summary` de `compaction.method` não está no settings.schema.json"
)]
fn reading_a_value_the_schema_does_not_describe_stops_a_debug_build() {
    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "snake_case")]
    #[allow(dead_code, reason = "Só os nomes das variantes importam ao teste.")]
    enum Method {
        Reference,
        Jev,
        Summary,
    }

    let _ = Settings::default().get::<Method>("compaction.method");
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "a chave `nada` não está no settings.schema.json")]
fn giving_a_key_the_schema_does_not_describe_stops_a_debug_build() {
    let _ = Settings::default().with("nada", json!(true));
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "a chave `sandbox.paths` não está no settings.schema.json")]
fn listing_a_key_the_schema_does_not_describe_stops_a_debug_build() {
    let _ = Settings::default().keys("sandbox.paths");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_check_refuses_a_hook_that_does_not_hold_and_warns_a_type_that_does_not_run_yet() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let workspace = workspace(&env).await;
    let instance = env.runtime.instance().settings();
    write(
        &instance,
        &json!({ "hooks": {
            "PreToolUse": [{ "matcher": "Edit(", "hooks": [{ "type": "command", "command": "x" }] }],
            "Stop": [{ "hooks": [
                { "type": "agent", "prompt": "Pode parar?" },
                { "type": "agent", "prompt": "De novo?" },
                { "type": "command", "command": "x", "if": "Bash(" },
            ] }],
        } }),
    );

    let check = env.runtime.check_settings(Some(workspace)).await.unwrap();

    let problems: Vec<(String, Option<&Path>)> = check
        .problems
        .iter()
        .map(|problem| match problem {
            RuntimeError::Settings(SettingsError::Invalid { key, file, .. }) => {
                (key.clone(), file.as_deref())
            }
            other => panic!("não é um valor inválido: {other:?}"),
        })
        .collect();
    assert_eq!(
        problems,
        [
            ("hooks.PreToolUse[0]".to_owned(), Some(instance.as_path())),
            (
                "hooks.Stop[0].hooks[2]".to_owned(),
                Some(instance.as_path())
            ),
        ]
    );
    assert!(check.problems.iter().all(RuntimeError::is_usage));
    assert_eq!(
        check.warnings,
        [format!(
            "o hook `agent` do Stop em {} é aceito e ainda não roda no Trama",
            instance.display()
        )]
    );
}

#[test]
fn the_login_shell_timeout_comes_from_the_instance_file_or_is_ten_seconds() {
    let dir = tempfile::tempdir().unwrap();
    let instance = trama_runtime::Instance::at(dir.path());
    let timeout = || trama_runtime::login_shell_timeout(&instance);

    assert_eq!(timeout(), std::time::Duration::from_secs(10));
    write(
        &instance.settings(),
        &json!({"login_shell": {"timeout": 3}}),
    );
    assert_eq!(timeout(), std::time::Duration::from_secs(3));
    write(
        &instance.settings(),
        &json!({"login_shell": {"timeout": 0}}),
    );
    assert_eq!(
        timeout(),
        trama_runtime::DEFAULT_LOGIN_SHELL_TIMEOUT,
        "a file that is not valid leaves the default"
    );
}
