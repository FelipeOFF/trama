//! A instância e o workspace pela API do runtime: o diretório da instância com o banco, e o
//! workspace do diretório de trabalho, aberto ou criado (H05, H29).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;

use common::{Env, TestServer, marker};
use trama_db::{DbError, WorkspaceUnavailable};
use trama_runtime::{Instance, Options, Runtime, RuntimeError};

#[tokio::test]
async fn opening_the_runtime_creates_the_instance_directory_with_the_database() {
    let dir = tempfile::tempdir().unwrap();
    let instance = Instance::at(dir.path().join("varias").join("pastas"));

    let options = Options::default().with_env(|_| None);
    let runtime = Runtime::open_with(instance.clone(), options).await.unwrap();

    assert_eq!(runtime.instance(), &instance);
    assert_eq!(instance.database(), instance.dir().join("trama.db"));
    assert!(instance.database().is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(instance.dir()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "as credenciais ficam no diretório");
    }
}

#[tokio::test]
async fn an_instance_that_cannot_hold_the_database_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("arquivo");
    fs::write(&file, "não é diretório").unwrap();
    let occupied = dir.path().join("ocupada");
    fs::create_dir_all(occupied.join("trama.db")).unwrap();
    let options = || Options::default().with_env(|_| None);

    let not_a_dir = Runtime::open_with(Instance::at(&file), options()).await;
    let no_database = Runtime::open_with(Instance::at(&occupied), options()).await;

    assert!(
        matches!(&not_a_dir, Err(RuntimeError::InstanceDir { path, .. }) if *path == file),
        "{not_a_dir:?}"
    );
    assert!(
        matches!(&no_database, Err(RuntimeError::Db(_))),
        "{no_database:?}"
    );
}

#[tokio::test]
async fn the_debug_of_the_runtime_and_its_options_leaves_the_environment_out() {
    let dir = tempfile::tempdir().unwrap();
    let options = Options::default().with_env(|_| Some("segredo-do-ambiente".to_owned()));

    let shown = format!("{options:?}");
    let runtime = Runtime::open_with(Instance::at(dir.path()), options)
        .await
        .unwrap();
    let shown_runtime = format!("{runtime:?}");

    for shown in [shown, shown_runtime] {
        assert!(!shown.contains("segredo"), "{shown}");
        assert!(shown.contains("flush_interval"), "{shown}");
    }
}

#[test]
fn the_instance_is_trama_home_when_set_and_dot_trama_in_home_otherwise() {
    let home = PathBuf::from("/casa/pessoa");
    let instance = |trama_home: Option<&str>, home: Option<PathBuf>| {
        Instance::resolve(trama_home.map(OsString::from), home)
    };

    assert_eq!(
        instance(Some("/outra/instancia"), Some(home.clone())).unwrap(),
        Instance::at("/outra/instancia")
    );
    for trama_home in [None, Some("")] {
        assert_eq!(
            instance(trama_home, Some(home.clone())).unwrap(),
            Instance::at("/casa/pessoa/.trama")
        );
    }
    for home in [None, Some(PathBuf::new())] {
        assert!(matches!(instance(None, home), Err(RuntimeError::NoHome)));
    }
}

#[tokio::test]
async fn a_directory_without_a_workspace_becomes_one_and_is_known_on_the_next_run() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let project = env.project();
    let inside = project.join("src").join("modulo");
    fs::create_dir_all(&inside).unwrap();

    let created = env.runtime.open_workspace(&project).await.unwrap();
    let again = env.runtime.open_workspace(&project).await.unwrap();
    let enclosing = env.runtime.open_workspace(&inside).await.unwrap();

    assert!(created.created);
    assert!(marker(&project).is_file());
    for known in [&again, &enclosing] {
        assert!(!known.created);
        assert_eq!(known.opened.workspace.id, created.opened.workspace.id);
        assert_eq!(known.opened.checkout.id, created.opened.checkout.id);
    }
    assert!(!marker(&inside).exists());
}

#[tokio::test]
async fn a_directory_inside_a_repository_without_a_workspace_is_refused() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let repository = env.project();
    fs::create_dir(repository.join(".git")).unwrap();
    let inside = repository.join("src");
    fs::create_dir(&inside).unwrap();

    let refused = env.runtime.open_workspace(&inside).await;

    assert!(
        matches!(
            &refused,
            Err(RuntimeError::Db(DbError::WorkspaceUnavailable(
                WorkspaceUnavailable::InsideRepository { .. }
            )))
        ),
        "{refused:?}"
    );
    assert!(!marker(&inside).exists());
}
