use super::platform_for;

#[test]
fn supported_targets_use_the_registry_keys() {
    for (os, arch, musl, expected) in [
        ("macos", "aarch64", false, "darwin-aarch64"),
        ("macos", "x86_64", false, "darwin-x86_64"),
        ("linux", "aarch64", false, "linux-aarch64"),
        ("linux", "x86_64", false, "linux-x86_64"),
        ("linux", "aarch64", true, "linux-aarch64-musl"),
        ("linux", "x86_64", true, "linux-x86_64-musl"),
        ("windows", "aarch64", false, "windows-aarch64"),
        ("windows", "x86_64", false, "windows-x86_64"),
    ] {
        assert_eq!(platform_for(os, arch, musl), Some(expected));
    }
}

#[test]
fn targets_without_a_release_fall_back_to_npm() {
    for (os, arch) in [
        ("freebsd", "x86_64"),
        ("linux", "riscv64"),
        ("linux", "arm"),
        ("macos", "unknown"),
        ("windows", "x86"),
    ] {
        assert_eq!(platform_for(os, arch, false), None);
        assert_eq!(platform_for(os, arch, true), None);
    }
}
