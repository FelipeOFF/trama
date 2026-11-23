//! O SSH pelo `ssh` do sistema: a mestra, o `ControlPersist`, a autenticação, o `known_hosts` da
//! instância e a chave do host lida sem autenticação.

use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use trama_environments::{Auth, Error, HostKey, SshTiming, Target, Transport};

use crate::common::fakes::{OTHER_HOST_KEY, hex};
use crate::common::xprotect;
use crate::support::{Remote, eventually};

const PASSWORD: &str = "senha-do-ssh-0123";
const PRIVATE_KEY: &str = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAAchave-do-teste-ssh\n-----END OPENSSH PRIVATE KEY-----\n";

#[tokio::test(flavor = "multi_thread")]
async fn every_connection_uses_the_system_ssh_without_a_config_file_and_with_the_destination() {
    let remote = Remote::new();
    let transport = remote.ssh("10m", Auth::Default);

    let out = transport.run("o teste", "echo oi", None).await.unwrap();

    assert_eq!(out, "oi\n");
    let calls = remote.fakes.calls("ssh");
    assert!(calls.len() >= 2, "{calls:?}");
    for call in &calls {
        assert!(!call.has("-F"), "{:?}", call.args);
        assert!(
            call.args
                .iter()
                .all(|arg| !arg.contains("SendEnv") && !arg.contains("SetEnv")),
            "{:?}",
            call.args
        );
        assert!(call.has("ana@vps"), "{:?}", call.args);
        assert_eq!(call.option("StrictHostKeyChecking").as_deref(), Some("yes"));
        assert_eq!(call.option("HostKeyAlias").as_deref(), Some("trama-vps"));
        assert_eq!(call.option("ConnectTimeout").as_deref(), Some("15"));
        assert_eq!(call.option("ServerAliveInterval").as_deref(), Some("15"));
        assert_eq!(call.option("ServerAliveCountMax").as_deref(), Some("3"));
        assert_eq!(
            call.option("GlobalKnownHostsFile").as_deref(),
            Some("/dev/null")
        );
        assert_eq!(
            call.option("UserKnownHostsFile").as_deref(),
            Some("known_hosts")
        );
        assert_eq!(
            call.cwd.canonicalize().unwrap(),
            remote.state().canonicalize().unwrap()
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_connect_timeout_and_the_keepalive_interval_come_from_the_transport_settings() {
    let remote = Remote::new();
    remote.accept();
    let mut settings = remote.settings(
        Target::Ssh {
            destination: "ana@vps".to_owned(),
            persist: "10m".to_owned(),
        },
        Auth::Default,
        Some(Remote::accepted()),
    );
    settings.timing = SshTiming {
        connect_timeout: Duration::from_secs(7),
        keepalive_interval: Duration::from_secs(90),
    };
    let transport = Transport::new(settings).unwrap();

    transport.run("o teste", "echo oi", None).await.unwrap();

    let calls = remote.fakes.calls("ssh");
    assert!(!calls.is_empty());
    for call in &calls {
        assert_eq!(call.option("ConnectTimeout").as_deref(), Some("7"));
        assert_eq!(call.option("ServerAliveInterval").as_deref(), Some("90"));
        assert_eq!(call.option("ServerAliveCountMax").as_deref(), Some("3"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_master_socket_is_short_and_lives_in_a_private_instance_folder_even_with_a_long_home() {
    let remote = Remote::new();
    let long = remote
        .dir
        .path()
        .join("uma-pasta-de-instancia-com-um-nome-bem-comprido-para-passar-do-limite-do-socket")
        .join("e-mais-um-nivel-com-outro-nome-comprido")
        .join("ssh");
    let key = Remote::accepted();
    trama_environments::write_known_hosts(&long, [("vps", &key)]).unwrap();
    let mut settings = remote.settings(
        Target::Ssh {
            destination: "ana@vps".to_owned(),
            persist: "10m".to_owned(),
        },
        Auth::Default,
        Some(key),
    );
    settings.state_dir.clone_from(&long);
    let transport = Transport::new(settings).unwrap();

    transport.connect().await.unwrap();

    assert!(long.as_os_str().len() > 104);
    let mode = std::fs::metadata(&long).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
    let master = remote
        .fakes
        .calls("ssh")
        .into_iter()
        .find(|call| call.option("ControlMaster").as_deref() == Some("yes"))
        .unwrap();
    let socket = master.option("ControlPath").unwrap();
    assert!(!socket.contains('/'), "{socket}");
    assert!(socket.len() < 32, "{socket}");
    assert!(long.join(&socket).exists());
    assert_eq!(
        master.cwd.canonicalize().unwrap(),
        long.canonicalize().unwrap()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_master_persists_for_connection_persist_and_zero_ends_it_with_the_process() {
    let remote = Remote::new();
    let lasting = remote.ssh("10m", Auth::Default);
    lasting.connect().await.unwrap();
    let master = remote
        .fakes
        .calls("ssh")
        .into_iter()
        .find(|call| call.option("ControlMaster").as_deref() == Some("yes"))
        .unwrap();
    assert_eq!(master.option("ControlPersist").as_deref(), Some("10m"));
    drop(lasting);
    let again = remote.ssh("10m", Auth::Default);
    assert_eq!(again.is_connected().await, Some(true));
    assert!(again.disconnect().await.unwrap());
    assert_eq!(again.is_connected().await, Some(false));

    let ending = remote.ssh("0", Auth::Default);
    ending.connect().await.unwrap();
    let master = remote
        .fakes
        .calls("ssh")
        .into_iter()
        .filter(|call| call.option("ControlMaster").as_deref() == Some("yes"))
        .nth(1)
        .unwrap();
    assert_eq!(master.option("ControlPersist").as_deref(), Some("no"));
    assert_eq!(ending.is_connected().await, Some(true));
    drop(ending);
    let after = remote.ssh("0", Auth::Default);
    let mut alive = Some(true);
    for _ in 0..3000 {
        alive = after.is_connected().await;
        if alive == Some(false) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(alive, Some(false));
}

#[tokio::test(flavor = "multi_thread")]
async fn calls_after_the_master_reuse_it_and_another_transport_reuses_it_without_authenticating() {
    let remote = Remote::new();
    remote.fakes.expect_private_key(PRIVATE_KEY);
    let auth = || Auth::PrivateKey {
        key: PRIVATE_KEY.to_owned(),
    };
    let first = remote.ssh("10m", auth());
    for _ in 0..3 {
        first.run("o teste", "true", None).await.unwrap();
    }
    let second = remote.ssh("10m", auth());
    second.run("o teste", "true", None).await.unwrap();

    let masters = remote
        .fakes
        .calls("ssh")
        .into_iter()
        .filter(|call| call.option("ControlMaster").as_deref() == Some("yes"))
        .count();
    assert_eq!(masters, 1);
    assert_eq!(remote.fakes.calls("ssh-add").len(), 1);
    assert_eq!(remote.fakes.calls("ssh-agent").len(), 1);
    first.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_password_reaches_ssh_through_askpass_with_require_force_and_never_as_an_argument() {
    let remote = Remote::new();
    remote.fakes.expect_password(PASSWORD);
    let askpass = remote.dir.path().join("askpass").join("trama");
    xprotect::known_executable(
        &askpass,
        "#!/bin/sh\nprintf '%s\\n' \"$TRAMA_TEST_PASSWORD\"\n",
    );
    let transport = remote.ssh(
        "10m",
        Auth::Password {
            askpass: askpass.clone(),
            env: vec![
                ("TRAMA_ASKPASS_ENVIRONMENT".into(), "vps".into()),
                (
                    "TRAMA_TEST_PASSWORD".into(),
                    format!("{PASSWORD}\n").trim().into(),
                ),
            ],
        },
    );

    transport.connect().await.unwrap();

    let master = remote
        .fakes
        .calls("ssh")
        .into_iter()
        .find(|call| call.option("ControlMaster").as_deref() == Some("yes"))
        .unwrap();
    assert_eq!(
        master.var("SSH_ASKPASS"),
        Some(askpass.display().to_string())
    );
    assert_eq!(master.var("SSH_ASKPASS_REQUIRE").as_deref(), Some("force"));
    assert_eq!(
        master.var("TRAMA_ASKPASS_ENVIRONMENT").as_deref(),
        Some("vps")
    );
    assert!(master.dir.join("askpass").exists());
    for call in remote.fakes.calls("ssh") {
        assert!(
            call.args.iter().all(|arg| !arg.contains(PASSWORD)),
            "{:?}",
            call.args
        );
    }
    let clients = remote
        .fakes
        .calls("ssh")
        .into_iter()
        .filter(|call| call.option("ControlMaster").as_deref() != Some("yes"));
    for call in clients {
        assert_eq!(call.var("SSH_ASKPASS_REQUIRE"), None);
        assert_eq!(call.option("BatchMode").as_deref(), Some("yes"));
    }
    transport.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_password_fails_the_connection_with_what_ssh_said() {
    let remote = Remote::new();
    remote.fakes.expect_password(PASSWORD);
    let askpass = remote.dir.path().join("askpass").join("trama");
    xprotect::known_executable(&askpass, "#!/bin/sh\necho errada\n");
    let transport = remote.ssh(
        "10m",
        Auth::Password {
            askpass,
            env: Vec::new(),
        },
    );

    let error = transport.connect().await.unwrap_err();

    assert!(matches!(error, Error::Failed { .. }), "{error}");
    assert!(error.to_string().contains("Permission denied"), "{error}");
    assert_eq!(transport.is_connected().await, Some(false));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_private_key_goes_to_a_temporary_agent_by_stdin_that_ends_once_the_master_is_open() {
    let remote = Remote::new();
    remote.fakes.expect_private_key(PRIVATE_KEY);
    let transport = remote.ssh(
        "10m",
        Auth::PrivateKey {
            key: PRIVATE_KEY.to_owned(),
        },
    );

    transport.connect().await.unwrap();

    let agent = &remote.fakes.calls("ssh-agent")[0];
    assert!(agent.has("-D"), "{:?}", agent.args);
    let socket = agent.args.last().unwrap().clone();
    let add = &remote.fakes.calls("ssh-add")[0];
    assert_eq!(add.args, ["-"]);
    assert_eq!(add.var("SSH_AUTH_SOCK"), Some(socket.clone()));
    let master = remote
        .fakes
        .calls("ssh")
        .into_iter()
        .find(|call| call.option("ControlMaster").as_deref() == Some("yes"))
        .unwrap();
    assert_eq!(master.var("SSH_AUTH_SOCK"), Some(socket.clone()));
    let pid = std::fs::read_to_string(agent.dir.join("pid")).unwrap();
    eventually("o fim do agente", || {
        !std::process::Command::new("kill")
            .args(["-0", pid.trim()])
            .status()
            .unwrap()
            .success()
    })
    .await;
    assert!(!remote.state().join(&socket).exists());
    let secret = PRIVATE_KEY.lines().nth(1).unwrap();
    assert!(!remote.fakes.recorded_text().contains(secret));
    for entry in std::fs::read_dir(remote.state()).unwrap() {
        let text = std::fs::read(entry.unwrap().path()).unwrap_or_default();
        assert!(!String::from_utf8_lossy(&text).contains(secret));
    }
    assert!(!remote.fakes.recorded_text().contains(&hex(PRIVATE_KEY)));
    transport.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn without_an_accepted_key_nothing_connects_and_another_key_fails_strictly() {
    let remote = Remote::new();
    let mut settings = remote.settings(
        Target::Ssh {
            destination: "ana@vps".to_owned(),
            persist: "10m".to_owned(),
        },
        Auth::Default,
        None,
    );
    let unaccepted = Transport::new(settings.clone()).unwrap();
    let error = unaccepted.connect().await.unwrap_err();
    assert!(matches!(error, Error::HostKeyNotAccepted { .. }), "{error}");
    assert!(error.to_string().contains("trama env test vps"), "{error}");
    assert!(remote.fakes.calls("ssh").is_empty());

    remote.accept();
    remote.fakes.set_host_key(OTHER_HOST_KEY);
    settings.host_key = Some(Remote::accepted());
    let changed = Transport::new(settings).unwrap();
    let error = changed.connect().await.unwrap_err();
    assert!(matches!(error, Error::HostKeyChanged { .. }), "{error}");
    assert!(error.to_string().contains("trama env test vps"), "{error}");
    let known = std::fs::read_to_string(remote.state().join("known_hosts")).unwrap();
    assert!(!known.contains(OTHER_HOST_KEY.split(' ').nth(1).unwrap()));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_host_key_is_read_without_authentication_outside_the_master_and_not_accepted() {
    let remote = Remote::new();
    let transport = Transport::new(remote.settings(
        Target::Ssh {
            destination: "ana@vps".to_owned(),
            persist: "10m".to_owned(),
        },
        Auth::Default,
        None,
    ))
    .unwrap();

    let key = transport.scan_host_key().await.unwrap();

    assert_eq!(key.kind, "ssh-ed25519");
    assert_eq!(
        key.fingerprint(),
        "SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU"
    );
    let calls = remote.fakes.calls("ssh");
    assert_eq!(calls.len(), 1);
    let scan = &calls[0];
    assert_eq!(
        scan.option("PreferredAuthentications").as_deref(),
        Some("none")
    );
    assert_eq!(scan.option("ControlPath").as_deref(), Some("none"));
    assert_eq!(scan.option("ControlMaster").as_deref(), Some("no"));
    assert!(!scan.has("-F"));
    assert!(!remote.state().join("known_hosts").exists());
    assert_eq!(std::fs::read_dir(remote.state()).unwrap().count(), 0);

    remote.fakes.unreachable();
    let error = transport.scan_host_key().await.unwrap_err();
    assert!(error.to_string().contains("Connection refused"), "{error}");
}

#[test]
fn a_host_key_is_found_in_a_known_hosts_file_by_the_key_even_with_hashed_hosts() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("known_hosts");
    let key = Remote::accepted();
    std::fs::write(
        &file,
        format!(
            "# comentário\n@revoked * {OTHER_HOST_KEY}\n|1|abc=|def= {}\n",
            crate::common::fakes::HOST_KEY
        ),
    )
    .unwrap();
    assert!(key.is_in(&file));
    let other = HostKey::from_line(&format!("x {OTHER_HOST_KEY}")).unwrap();
    assert!(!other.is_in(&file));
    assert!(!key.is_in(&dir.path().join("nenhum")));
    assert_eq!(
        other.to_string(),
        "ssh-ed25519 SHA256:jVEpde5I7xx+8CRYMqSQCAPl3OufLsxaPAYxcCFtosY"
    );
    assert_eq!(HostKey::from_line("host ssh-ed25519 não-é-base64"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_destination_that_looks_like_an_option_is_refused() {
    let remote = Remote::new();
    let error = Transport::new(remote.settings(
        Target::Ssh {
            destination: "-oProxyCommand=touch".to_owned(),
            persist: "10m".to_owned(),
        },
        Auth::Default,
        None,
    ))
    .unwrap_err();
    assert!(matches!(error, Error::InvalidTarget { .. }), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_that_ssh_add_refuses_fails_the_connection_and_ends_the_agent() {
    let remote = Remote::new();
    remote.fakes.expect_private_key(PRIVATE_KEY);
    let transport = remote.ssh(
        "10m",
        Auth::PrivateKey {
            key: "outra chave".to_owned(),
        },
    );

    let error = transport.connect().await.unwrap_err();

    assert!(error.to_string().contains("ssh-add"), "{error}");
    assert!(error.to_string().contains("invalid format"), "{error}");
    assert!(remote.fakes.calls("ssh").is_empty());
    let agent = &remote.fakes.calls("ssh-agent")[0];
    let pid = std::fs::read_to_string(agent.dir.join("pid")).unwrap();
    eventually("o fim do agente", || {
        !std::process::Command::new("kill")
            .args(["-0", pid.trim()])
            .status()
            .unwrap()
            .success()
    })
    .await;
}

#[test]
fn the_debug_of_an_auth_leaves_the_private_key_out() {
    let key = Auth::PrivateKey {
        key: PRIVATE_KEY.to_owned(),
    };
    let password = Auth::Password {
        askpass: "/bin/trama".into(),
        env: vec![("TRAMA_ASKPASS_ENVIRONMENT".into(), "vps".into())],
    };

    assert_eq!(format!("{key:?}"), "PrivateKey(..)");
    assert_eq!(format!("{:?}", Auth::Default), "Default");
    assert!(format!("{password:?}").contains("/bin/trama"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_turn_ssh_config_reaches_the_environment_through_the_open_master_without_a_secret() {
    let remote = Remote::new();
    remote.fakes.expect_password(PASSWORD);
    let askpass = remote.dir.path().join("askpass").join("trama");
    xprotect::known_executable(
        &askpass,
        "#!/bin/sh\nprintf '%s\\n' \"$TRAMA_TEST_PASSWORD\"\n",
    );
    let transport = remote.ssh(
        "10m",
        Auth::Password {
            askpass,
            env: vec![("TRAMA_TEST_PASSWORD".into(), PASSWORD.into())],
        },
    );
    transport.connect().await.unwrap();
    let config = transport.ssh_config_host("trama-vps").unwrap();
    let file = remote.dir.path().join("turno.conf");
    std::fs::write(&file, &config).unwrap();
    let before = remote.fakes.calls("ssh").len();

    let out = std::process::Command::new("ssh")
        .args([
            "-F".as_ref(),
            file.as_os_str(),
            "trama-vps".as_ref(),
            "echo oi".as_ref(),
        ])
        .env("PATH", remote.fakes.path())
        .current_dir(remote.dir.path())
        .output()
        .unwrap();

    assert_eq!(String::from_utf8_lossy(&out.stdout), "oi\n", "{out:?}");
    assert!(config.starts_with("Host trama-vps\n"), "{config}");
    assert!(config.contains("ControlMaster no"), "{config}");
    assert!(config.contains("BatchMode yes"), "{config}");
    assert!(config.contains("StrictHostKeyChecking yes"), "{config}");
    assert!(!config.contains(PASSWORD), "{config}");
    let socket = remote.state().join(
        remote
            .fakes
            .calls("ssh")
            .into_iter()
            .find_map(|call| call.option("ControlPath"))
            .unwrap(),
    );
    assert!(
        config.contains(&format!("ControlPath \"{}\"", socket.display())),
        "{config}"
    );
    let call = &remote.fakes.calls("ssh")[before];
    assert!(call.has("-F"), "{:?}", call.args);
    assert!(!call.dir.join("askpass").exists());
    assert_eq!(call.var("SSH_ASKPASS"), None);
    transport.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_master_the_turn_ssh_config_fails_instead_of_asking_for_a_password() {
    let remote = Remote::new();
    let transport = remote.ssh("10m", Auth::Default);
    let file = remote.dir.path().join("turno.conf");
    std::fs::write(&file, transport.ssh_config_host("trama-vps").unwrap()).unwrap();

    let out = std::process::Command::new("ssh")
        .args([
            "-F".as_ref(),
            file.as_os_str(),
            "trama-vps".as_ref(),
            "echo oi".as_ref(),
        ])
        .env("PATH", remote.fakes.path())
        .output()
        .unwrap();

    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
}

#[test]
fn only_an_ssh_environment_has_a_turn_ssh_config_and_the_destination_splits_into_user_and_host() {
    let remote = Remote::new();
    assert!(
        remote
            .docker("docker")
            .ssh_config_host("trama-vps")
            .is_none()
    );
    let config = remote
        .ssh("10m", Auth::Default)
        .ssh_config_host("trama-vps")
        .unwrap();
    assert!(config.contains("\n  HostName vps\n"), "{config}");
    assert!(config.contains("\n  User ana\n"), "{config}");
    assert!(config.contains("\n  HostKeyAlias trama-vps\n"), "{config}");
    let alias = Transport::new(remote.settings(
        Target::Ssh {
            destination: "meu-alias".to_owned(),
            persist: "10m".to_owned(),
        },
        Auth::Default,
        Some(Remote::accepted()),
    ))
    .unwrap()
    .ssh_config_host("trama-vps")
    .unwrap();
    assert!(alias.contains("\n  HostName meu-alias\n"), "{alias}");
    assert!(!alias.contains("User "), "{alias}");
}
