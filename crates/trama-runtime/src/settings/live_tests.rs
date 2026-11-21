// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::{Changed, LiveSettings, Source};
use crate::settings::Scope;

/// Um arquivo da instância numa pasta temporária.
struct File {
    _dir: tempfile::TempDir,
    path: PathBuf,
}

impl File {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        Self { _dir: dir, path }
    }

    fn write(&self, text: &str) {
        fs::write(&self.path, text).unwrap();
    }

    fn files(&self) -> Vec<(Scope, PathBuf)> {
        vec![(Scope::Instance, self.path.clone())]
    }
}

/// O `auto_resume` que as settings lidas agora dão ao arquivo.
fn auto_resume(live: &LiveSettings, file: &File) -> Option<bool> {
    live.read(file.files()).unwrap().get("auto_resume").unwrap()
}

fn values(value: &Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

fn change(file: &Path, previous: &Value, current: &Value) -> Changed {
    Changed {
        source: Source::Trama(Scope::Instance),
        file: file.to_path_buf(),
        previous: values(previous),
        current: values(current),
    }
}

#[test]
fn several_versions_before_the_round_are_one_change_from_the_first_to_the_last() {
    let (live, file) = (LiveSettings::default(), File::new());
    file.write(r#"{"auto_resume": true}"#);
    auto_resume(&live, &file);
    file.write(r#"{"auto_resume": false}"#);
    auto_resume(&live, &file);
    file.write(r#"{"auto_resume": false, "hooks": {}}"#);

    assert_eq!(auto_resume(&live, &file), Some(false));

    assert_eq!(
        live.take_changed(&file.files(), &[]),
        [change(
            &file.path,
            &json!({ "auto_resume": true }),
            &json!({ "auto_resume": false, "hooks": {} })
        )]
    );
    assert!(live.take_changed(&file.files(), &[]).is_empty());
}

#[test]
fn a_file_that_comes_back_before_the_round_or_only_changes_its_spaces_did_not_change() {
    let (live, file) = (LiveSettings::default(), File::new());
    file.write(r#"{"auto_resume": true}"#);
    auto_resume(&live, &file);
    file.write(r#"{"auto_resume": false}"#);
    auto_resume(&live, &file);
    file.write("{ \"auto_resume\" : true }\n");

    assert_eq!(auto_resume(&live, &file), Some(true));

    assert!(live.take_changed(&file.files(), &[]).is_empty());
}

#[test]
fn a_reverted_file_keeps_the_previous_version_until_it_changes_again() {
    let (live, file) = (LiveSettings::default(), File::new());
    file.write(r#"{"auto_resume": true}"#);
    auto_resume(&live, &file);
    file.write(r#"{"auto_resume": false}"#);
    auto_resume(&live, &file);
    let [taken] = <[Changed; 1]>::try_from(live.take_changed(&file.files(), &[])).unwrap();

    live.revert(&taken);

    assert_eq!(auto_resume(&live, &file), Some(true));
    assert!(live.take_changed(&file.files(), &[]).is_empty());
    file.write("{}");
    assert_eq!(auto_resume(&live, &file), None);
    assert_eq!(
        live.take_changed(&file.files(), &[]),
        [change(
            &file.path,
            &json!({ "auto_resume": true }),
            &json!({})
        )]
    );
}

#[test]
fn a_round_takes_only_the_changes_of_its_own_files() {
    let live = LiveSettings::default();
    let (mine, other) = (File::new(), File::new());
    for file in [&mine, &other] {
        file.write(r#"{"auto_resume": true}"#);
        auto_resume(&live, file);
        file.write(r#"{"auto_resume": false}"#);
        auto_resume(&live, file);
    }

    let taken: Vec<PathBuf> = live
        .take_changed(&mine.files(), &[])
        .into_iter()
        .map(|change| change.file)
        .collect();

    assert_eq!(taken, [mine.path]);
    assert_eq!(live.take_changed(&other.files(), &[]).len(), 1);
}
