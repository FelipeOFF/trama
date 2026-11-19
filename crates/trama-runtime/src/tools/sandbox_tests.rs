// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::ffi::OsStr;
use std::path::Path;

use super::{Policy, SandboxError};

fn policy() -> Policy {
    Policy::new(
        Path::new("/projeto"),
        Path::new("/tmp"),
        Some(Path::new("/casa")),
    )
}

#[test]
fn a_platform_without_a_sandbox_refuses_to_wrap_the_command_with_the_reason() {
    for platform in ["linux", "windows", "freebsd"] {
        let refused = policy().wrap(platform, OsStr::new("/bin/sh"), [OsStr::new("-c")]);

        assert_eq!(
            refused,
            Err(SandboxError::UnsupportedPlatform(platform.to_owned()))
        );
        assert_eq!(
            refused.unwrap_err().to_string(),
            format!("there is no terminal sandbox on {platform}; it exists only on macOS")
        );
    }
}
