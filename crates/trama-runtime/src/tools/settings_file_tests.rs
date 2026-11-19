use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Map, Value, json};

use super::update;

fn on_disk(file: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap()
}

/// As settings com `sandbox.enabled` ligado.
async fn with_sandbox(values: Map<String, Value>) -> Result<Map<String, Value>, String> {
    let mut values = values;
    values.insert("sandbox".to_owned(), json!({ "enabled": true }));
    Ok(values)
}

#[tokio::test]
async fn a_write_of_another_process_between_the_read_and_the_write_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    fs::write(&file, r#"{ "auto_resume": false }"#).unwrap();
    let calls = AtomicUsize::new(0);

    let written = update(file.clone(), |values| {
        if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            // Outro processo grava depois da leitura e antes da gravação da tool.
            fs::write(
                &file,
                r#"{ "auto_resume": false, "model": "openai/gpt-5.6-sol" }"#,
            )
            .unwrap();
        }
        with_sandbox(values)
    })
    .await
    .unwrap();

    let expected = json!({
        "auto_resume": false,
        "model": "openai/gpt-5.6-sol",
        "sandbox": { "enabled": true },
    });
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(on_disk(&file), expected);
    assert_eq!(Value::Object(written), expected);
}

#[tokio::test]
async fn a_file_that_keeps_changing_is_left_with_the_other_writes_and_nothing_of_the_tool() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let calls = AtomicUsize::new(0);

    let refused = update(file.clone(), |values| {
        let call = calls.fetch_add(1, Ordering::SeqCst);
        fs::write(
            &file,
            format!(r#"{{ "terminal": {{ "max_timeout_ms": {call} }} }}"#),
        )
        .unwrap();
        with_sandbox(values)
    })
    .await;

    assert!(refused.unwrap_err().contains("kept changing"));
    assert_eq!(calls.load(Ordering::SeqCst), 5);
    assert_eq!(
        on_disk(&file),
        json!({ "terminal": { "max_timeout_ms": 4 } })
    );
}

#[tokio::test]
async fn the_write_replaces_the_file_whole_keeps_its_permissions_and_leaves_no_temporary() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    fs::write(&file, r#"{"auto_resume":false}"#).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let new = dir.path().join(".trama").join("settings.json");

    update(file.clone(), with_sandbox).await.unwrap();
    update(new.clone(), with_sandbox).await.unwrap();

    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "{\n  \"auto_resume\": false,\n  \"sandbox\": {\n    \"enabled\": true\n  }\n}\n"
    );
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&file), 0o600);
    assert_eq!(mode(&new), 0o644);
    let names: Vec<String> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
}

#[tokio::test]
async fn a_symlinked_settings_file_stays_a_symlink_and_its_target_gets_the_write() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("dotfiles").join("settings.json");
    fs::create_dir_all(real.parent().unwrap()).unwrap();
    fs::write(&real, "{}").unwrap();
    let link = dir.path().join("settings.json");
    std::os::unix::fs::symlink(&real, &link).unwrap();

    update(link.clone(), with_sandbox).await.unwrap();

    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(on_disk(&real), json!({ "sandbox": { "enabled": true } }));
}

#[tokio::test]
async fn a_refused_change_a_malformed_file_or_an_unchanged_one_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    fs::write(&file, r#"{"auto_resume":false}"#).unwrap();

    let refused = update(file.clone(), |_| async { Err("recusada".to_owned()) }).await;
    let unchanged = update(file.clone(), |values| async { Ok(values) }).await;
    fs::write(&file, "[1]").unwrap();
    let malformed = update(file.clone(), with_sandbox).await;
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    let unreadable = update(file.clone(), with_sandbox).await;

    assert_eq!(refused.unwrap_err(), "recusada");
    assert_eq!(
        unchanged.unwrap(),
        Map::from_iter([("auto_resume".to_owned(), json!(false))])
    );
    assert!(malformed.unwrap_err().contains("objeto"));
    assert!(unreadable.unwrap_err().contains("cannot be read"));
}
