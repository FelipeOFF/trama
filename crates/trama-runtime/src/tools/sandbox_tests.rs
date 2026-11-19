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

#[test]
fn the_submodule_folders_on_the_way_to_each_git_directory_are_protected_from_renames() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let modules = root.join(".git/modules");
    for git_dir in ["libs/core", "libs/core/modules/inner", "app"] {
        std::fs::create_dir_all(modules.join(git_dir)).unwrap();
        std::fs::write(modules.join(git_dir).join("HEAD"), "ref: refs/heads/main\n").unwrap();
    }
    std::fs::write(modules.join("solto"), "").unwrap();

    let protected = Policy::new(&root, Path::new("/tmp"), None).protected;

    for entry in ["libs", "libs/core", "libs/core/modules/inner", "app"] {
        let pattern = super::exactly(&modules.join(entry), "(/info)?");
        assert!(protected.contains(&pattern), "{entry}: {protected:?}");
    }
    assert!(
        !protected.iter().any(|pattern| pattern.contains("solto")),
        "{protected:?}"
    );
}

#[test]
fn a_global_git_config_that_is_a_symlink_protects_its_target_too() {
    let dir = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(home.join("dotfiles/git")).unwrap();
    std::fs::write(home.join("dotfiles/gitconfig"), "").unwrap();
    std::os::unix::fs::symlink("dotfiles/gitconfig", home.join(".gitconfig")).unwrap();
    std::fs::create_dir(home.join(".config")).unwrap();
    std::os::unix::fs::symlink("../dotfiles/git", home.join(".config/git")).unwrap();

    let protected = Policy::new(Path::new("/projeto"), Path::new("/tmp"), Some(&home)).protected;

    for (target, below) in [("dotfiles/gitconfig", ""), ("dotfiles/git", "(/.*)?")] {
        let pattern = super::exactly(&home.join(target), below);
        assert!(protected.contains(&pattern), "{target}: {protected:?}");
    }
}
