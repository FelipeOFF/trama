#![cfg(test)]

use std::path::PathBuf;
use std::process::Command;

use trama_acp::install::{Distribution, Installation};
use trama_acp::{AgentCommand, EXECUTABLE_ENV, RelativeExecutable, user_shell};

#[test]
fn executable_and_shell_environment_are_read_in_an_isolated_process() {
    const CASE: &str = "TRAMA_COMMAND_ENV_CASE";
    if let Ok(case) = std::env::var(CASE) {
        check_environment(&case);
        return;
    }
    for case in ["unset", "empty", "relative", "absolute"] {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "command_environment::executable_and_shell_environment_are_read_in_an_isolated_process",
            ])
            .env_clear()
            .env(CASE, case);
        match case {
            "empty" => {
                child.env(EXECUTABLE_ENV, "").env("SHELL", "");
            }
            "relative" => {
                child
                    .env(EXECUTABLE_ENV, "bin/agent")
                    .env("SHELL", "/custom/shell");
            }
            "absolute" => {
                child
                    .env(EXECUTABLE_ENV, "/trama-test/fake-agent")
                    .env("SHELL", "/custom/shell");
            }
            _ => {}
        }
        let output = child.output().unwrap();
        assert!(
            output.status.success(),
            "{case}: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}

fn check_environment(case: &str) {
    let command = AgentCommand::from_env();
    let installation = Installation::from_env();
    match case {
        "unset" => {
            assert_eq!(command.unwrap(), None);
            assert!(installation.unwrap().is_none());
        }
        "empty" | "relative" => {
            let path = if case == "empty" { "" } else { "bin/agent" };
            assert_eq!(command.unwrap_err(), RelativeExecutable(path.into()));
            assert_eq!(installation.unwrap_err(), RelativeExecutable(path.into()));
        }
        "absolute" => {
            let command = command.unwrap().unwrap();
            let installation = installation.unwrap().unwrap();
            assert_eq!(command.program, PathBuf::from("/trama-test/fake-agent"));
            assert!(command.args.is_empty());
            assert!(command.env.is_empty());
            assert_eq!(installation.command(), &command);
            assert_eq!(installation.distribution(), Distribution::Override);
            assert_eq!(installation.version(), None);
            assert_eq!(installation.dir(), None);
        }
        _ => panic!("unexpected test case"),
    }
    let expected = if matches!(case, "empty" | "unset") {
        "/bin/sh"
    } else {
        "/custom/shell"
    };
    assert_eq!(user_shell(), PathBuf::from(expected));
}
