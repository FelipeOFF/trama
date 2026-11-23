//! O envio do `trama-remote` pelo bootstrap POSIX: a versão ausente, o hash errado, o binário
//! certo e o binário que falta para a plataforma.

use std::os::unix::fs::PermissionsExt;

use trama_environments::{Auth, Error, install, local_sha256};

use crate::common::fakes::remote_binaries;
use crate::support::Remote;

const VERSION: &str = "0.1.0";

fn mode(path: &std::path::Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_version_is_sent_to_a_private_folder_and_then_not_sent_again() {
    let remote = Remote::new();
    let transport = remote.ssh("10m", Auth::Default);
    let binaries = remote_binaries();

    let first = install(&transport, &binaries, VERSION).await.unwrap();

    assert!(first.uploaded);
    let installed = remote.fakes.installed(VERSION);
    let local = std::fs::read(binaries.join("trama-remote")).unwrap();
    assert_eq!(std::fs::read(&installed).unwrap(), local);
    assert_eq!(first.sha256, local_sha256(&local));
    assert_eq!(first.path, installed.display().to_string());
    assert_eq!(
        mode(&remote.fakes.remote_home().join(".trama-remote")),
        0o700
    );
    assert_eq!(mode(installed.parent().unwrap()), 0o700);
    assert_eq!(mode(&installed), 0o700);
    let leftovers: Vec<_> = std::fs::read_dir(installed.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(leftovers, ["trama-remote"]);
    assert_eq!(first.platform.os, std::env::consts::OS);
    assert_eq!(first.platform.arch, std::env::consts::ARCH);

    let calls = remote.fakes.calls("ssh").len();
    let second = install(&transport, &binaries, VERSION).await.unwrap();
    assert!(!second.uploaded);
    assert_eq!(remote.fakes.calls("ssh").len(), calls + 1);
    transport.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_probe_makes_the_folders_private_again_even_when_the_binary_matches() {
    let remote = Remote::new();
    let transport = remote.ssh("10m", Auth::Default);
    let binaries = remote_binaries();
    install(&transport, &binaries, VERSION).await.unwrap();
    let installed = remote.fakes.installed(VERSION);
    let root = remote.fakes.remote_home().join(".trama-remote");
    for dir in [&root, &installed.parent().unwrap().to_path_buf()] {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let again = install(&transport, &binaries, VERSION).await.unwrap();

    assert!(!again.uploaded);
    assert_eq!(mode(&root), 0o700);
    assert_eq!(mode(installed.parent().unwrap()), 0o700);
    transport.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_binary_with_the_wrong_hash_is_sent_again_before_running() {
    let remote = Remote::new();
    let installed = remote.fakes.installed(VERSION);
    std::fs::create_dir_all(installed.parent().unwrap()).unwrap();
    std::fs::write(&installed, "#!/bin/sh\necho trocado\n").unwrap();
    let transport = remote.ssh("10m", Auth::Default);
    let binaries = remote_binaries();

    let sent = install(&transport, &binaries, VERSION).await.unwrap();

    assert!(sent.uploaded);
    assert_eq!(
        std::fs::read(&installed).unwrap(),
        std::fs::read(binaries.join("trama-remote")).unwrap()
    );
    transport.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_right_binary_is_not_sent_and_the_upload_uses_only_the_session_stdin() {
    let remote = Remote::new();
    let binaries = remote_binaries();
    remote
        .fakes
        .preinstall(VERSION, &binaries.join("trama-remote"));
    let transport = remote.ssh("10m", Auth::Default);

    let found = install(&transport, &binaries, VERSION).await.unwrap();

    assert!(!found.uploaded);
    assert!(
        remote
            .fakes
            .installed(VERSION)
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink()
    );
    transport.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_binary_for_the_platform_the_install_says_which_one_is_missing() {
    let remote = Remote::new();
    remote.fakes.set_uname("Linux riscv64");
    let transport = remote.ssh("10m", Auth::Default);

    let error = install(&transport, &remote_binaries(), VERSION)
        .await
        .unwrap_err();

    let Error::MissingBinary { os, arch, path, .. } = &error else {
        panic!("{error}");
    };
    assert_eq!((os.as_str(), arch.as_str()), ("linux", "riscv64"));
    assert!(
        path.ends_with("trama-remote-linux-riscv64"),
        "{}",
        path.display()
    );
    assert!(error.to_string().contains("linux riscv64"), "{error}");
    assert!(!remote.fakes.installed(VERSION).exists());
    transport.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_binary_named_for_the_platform_wins_over_the_one_cargo_built() {
    let remote = Remote::new();
    remote.fakes.set_uname("Linux x86_64");
    let binaries = remote.dir.path().join("binarios");
    std::fs::create_dir_all(&binaries).unwrap();
    std::fs::write(
        binaries.join("trama-remote-linux-x86_64"),
        "binário de linux",
    )
    .unwrap();
    let transport = remote.ssh("10m", Auth::Default);

    let sent = install(&transport, &binaries, VERSION).await.unwrap();

    assert_eq!(sent.platform.to_string(), "linux x86_64");
    assert_eq!(
        std::fs::read_to_string(remote.fakes.installed(VERSION)).unwrap(),
        "binário de linux"
    );
    transport.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_noisy_login_on_stdout_does_not_change_what_the_probe_reads() {
    let remote = Remote::new();
    remote.fakes.noisy();
    let transport = remote.ssh("10m", Auth::Default);
    let binaries = remote_binaries();

    let first = install(&transport, &binaries, VERSION).await.unwrap();
    let second = install(&transport, &binaries, VERSION).await.unwrap();

    assert!(first.uploaded);
    assert!(!second.uploaded, "o hash do binário enviado não se leu");
    assert_eq!(first.platform.os, std::env::consts::OS);
    assert_eq!(first.home, remote.fakes.remote_home().display().to_string());
    assert_eq!(
        first.path,
        remote.fakes.installed(VERSION).display().to_string()
    );
    transport.disconnect().await.unwrap();
}
