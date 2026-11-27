"""The macOS app install script, run against a fake `cargo`: no release build happens.

Each test uses a temporary repository and home directory, with fake `cargo`, `df` and `open`
commands. The signing and bundle replacement use the real macOS tools and filesystem.
"""

import plistlib
import shutil
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent

FAKE_CARGO = """#!/bin/sh
set -eu
target=${CARGO_TARGET_DIR:-${CARGO_BUILD_TARGET_DIR:-target}}
case $target in
    /*) ;;
    *) target="$PWD/$target" ;;
esac
if [ "$1" = metadata ]; then
    printf '{"target_directory":"%s","build_directory":"%s"}\\n' \
        "$target" "${FAKE_BUILD_DIR:-$target}"
    exit 0
fi
printf '%s\\n' "$*" >> "$FAKE_LOG/cargo"
if [ -n "${CARGO_BUILD_TARGET:-}" ]; then
    target="$target/$CARGO_BUILD_TARGET"
fi
mkdir -p "$target/release"
executable="$target/release/trama-app"
cp "$FAKE_BINARY" "$executable"
printf '{"reason":"compiler-artifact","target":{"name":"trama-app"},"executable":"%s"}\\n' "$executable"
"""

FAKE_DF = """#!/bin/sh
printf '%s\\n' "$2" >> "$FAKE_LOG/df"
printf 'Filesystem 1024-blocks Used Available Capacity Mounted-on\\n'
printf '/dev/fake 41943040 0 %s 0%% /\\n' "$FAKE_DISK_KIB"
"""

FAKE_OPEN = """#!/bin/sh
printf '%s\\n' "$*" >> "$FAKE_LOG/open"
"""


@unittest.skipUnless(sys.platform == "darwin", "the app bundle is macOS only")
class InstallAppTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        base = Path(self.directory.name).resolve()
        self.root = base / "repo with spaces"
        (self.root / "scripts").mkdir(parents=True)
        shutil.copy(SCRIPTS / "install_app.sh", self.root / "scripts")
        shutil.copytree(SCRIPTS / "macos", self.root / "scripts" / "macos")
        (self.root / "Cargo.toml").write_text(
            '[workspace]\nmembers = []\n\n[workspace.package]\nversion = "9.8.7"\n'
            'edition = "2024"\n')
        self.home = base / "home"
        self.home.mkdir()
        self.log = base / "log"
        self.log.mkdir()
        bin_dir = base / "bin"
        bin_dir.mkdir()
        for name, body in (("cargo", FAKE_CARGO), ("df", FAKE_DF), ("open", FAKE_OPEN)):
            (bin_dir / name).write_text(body)
            (bin_dir / name).chmod(0o755)
        # A real Mach-O, so codesign signs the bundle the way it signs the release build.
        self.binary = base / "trama-app"
        shutil.copy("/usr/bin/true", self.binary)
        self.env = {
            "PATH": f"{bin_dir}:/usr/bin:/bin:/usr/sbin:/sbin",
            "HOME": str(self.home),
            "FAKE_LOG": str(self.log),
            "FAKE_BINARY": str(self.binary),
            "FAKE_DISK_KIB": str(20 * 1024**2),
        }
        self.app = self.home / "Applications" / "Trama.app"

    def tearDown(self):
        self.directory.cleanup()

    def install(self, cwd=None, script=None, **env):
        script = script or self.root / "scripts" / "install_app.sh"
        return subprocess.run(["/bin/sh", str(script)],
                              cwd=cwd or self.root, env={**self.env, **env},
                              capture_output=True, text=True, check=False)

    def assert_installed(self, result):
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def cargo_calls(self):
        path = self.log / "cargo"
        return path.read_text().splitlines() if path.exists() else []

    def test_installs_a_signed_bundle_with_the_release_build_in_applications(self):
        result = self.install()

        self.assert_installed(result)
        self.assertEqual(self.cargo_calls(), [
            "build --release --locked -p trama-app --bin trama-app "
            "--message-format=json-render-diagnostics",
        ])
        with open(self.app / "Contents" / "Info.plist", "rb") as plist:
            info = plistlib.load(plist)
        self.assertEqual(info["CFBundleName"], "Trama")
        self.assertEqual(info["CFBundleDisplayName"], "Trama")
        self.assertEqual(info["CFBundleExecutable"], "trama-app")
        self.assertEqual(info["CFBundleIdentifier"], "io.github.felipeoff.trama")
        self.assertEqual(info["CFBundlePackageType"], "APPL")
        self.assertEqual(info["CFBundleShortVersionString"], "9.8.7")
        self.assertEqual(info["CFBundleVersion"], "9.8.7")
        self.assertEqual(info["CFBundleIconFile"], "AppIcon")
        self.assertTrue(info["NSHighResolutionCapable"])
        executable = self.app / "Contents" / "MacOS" / "trama-app"
        # The fake build is `true`: the installed executable is the build when it runs and
        # exits 0.
        self.assertEqual(subprocess.run([executable], check=False).returncode, 0)
        icon = (self.app / "Contents" / "Resources" / "AppIcon.icns").read_bytes()
        self.assertEqual(icon[:4], b"icns")
        verify = subprocess.run(["codesign", "--verify", "--strict", "--verbose=2",
                                 str(self.app)], capture_output=True, text=True, check=False)
        self.assertEqual(verify.returncode, 0, verify.stderr)
        details = subprocess.run(["codesign", "--display", "--verbose=2", str(self.app)],
                                 capture_output=True, text=True, check=False).stderr
        self.assertIn("Signature=adhoc", details)
        self.assertIn("Identifier=io.github.felipeoff.trama", details)
        # The person opens the app; the script never opens it nor touches the instance.
        self.assertFalse((self.log / "open").exists())
        self.assertFalse((self.home / ".trama").exists())

    def test_running_again_replaces_the_installed_app_with_the_new_build(self):
        self.assert_installed(self.install())
        stale = self.app / "Contents" / "Resources" / "stale.txt"
        stale.write_text("a file of the previous version")
        (self.root / "Cargo.toml").write_text(
            (self.root / "Cargo.toml").read_text().replace("9.8.7", "9.9.0"))
        newer = self.binary.with_name("newer")
        shutil.copy("/usr/bin/false", newer)

        result = self.install(FAKE_BINARY=str(newer))

        self.assert_installed(result)
        self.assertEqual(len(self.cargo_calls()), 2)
        # The new build is `false`.
        executable = self.app / "Contents" / "MacOS" / "trama-app"
        self.assertEqual(subprocess.run([executable], check=False).returncode, 1)
        with open(self.app / "Contents" / "Info.plist", "rb") as plist:
            self.assertEqual(plistlib.load(plist)["CFBundleShortVersionString"], "9.9.0")
        self.assertFalse(stale.exists())
        self.assertEqual(sorted(path.name for path in self.app.parent.iterdir()), ["Trama.app"])
        verify = subprocess.run(["codesign", "--verify", "--strict", str(self.app)],
                                capture_output=True, text=True, check=False)
        self.assertEqual(verify.returncode, 0, verify.stderr)

    def test_builds_in_the_repository_from_any_folder_and_honors_cargo_target_dir(self):
        result = self.install(cwd=self.home, CARGO_TARGET_DIR="build")

        self.assert_installed(result)
        # A relative CARGO_TARGET_DIR is the repository's, where the script runs cargo.
        self.assertTrue((self.root / "build" / "release" / "trama-app").exists())
        self.assertFalse((self.root / "target").exists())
        self.assertTrue((self.app / "Contents" / "MacOS" / "trama-app").exists())

    def test_checks_cargos_build_disk_and_packs_the_reported_artifact(self):
        configured_target = self.root / "configured"
        configured_target.mkdir()
        build_dir = self.root / "intermediate"
        build_dir.mkdir()

        result = self.install(script="scripts/install_app.sh", CDPATH=".",
                              CARGO_BUILD_TARGET_DIR="configured",
                              CARGO_BUILD_TARGET="aarch64-apple-darwin",
                              FAKE_BUILD_DIR=str(build_dir))

        self.assert_installed(result)
        self.assertEqual((self.log / "df").read_text().splitlines(), [str(build_dir)])
        self.assertTrue((configured_target / "aarch64-apple-darwin/release/trama-app").exists())
        self.assertFalse((self.root / "target").exists())
        self.assertTrue((self.app / "Contents" / "MacOS" / "trama-app").exists())

    def test_stops_before_the_build_when_the_disk_lacks_space(self):
        result = self.install(FAKE_DISK_KIB=str(20 * 1024**2 - 1))

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("the release build needs 20 GiB", result.stderr)
        self.assertEqual(self.cargo_calls(), [])
        self.assertFalse(self.app.exists())

    def test_rejects_an_invalid_disk_threshold_before_building(self):
        for value in ("20GiB", "-1", "9999999999999999999999"):
            with self.subTest(value=value):
                result = self.install(TRAMA_APP_MIN_FREE_GIB=value)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("TRAMA_APP_MIN_FREE_GIB", result.stderr)
        self.assertEqual(self.cargo_calls(), [])

    def test_concurrent_installs_publish_one_signed_bundle(self):
        with ThreadPoolExecutor(max_workers=2) as pool:
            first = pool.submit(self.install, CARGO_TARGET_DIR="build-a")
            second = pool.submit(self.install, CARGO_TARGET_DIR="build-b")
            self.assert_installed(first.result())
            self.assert_installed(second.result())

        self.assertEqual(len(self.cargo_calls()), 2)
        self.assertEqual(sorted(path.name for path in self.app.parent.iterdir()), ["Trama.app"])
        verify = subprocess.run(["codesign", "--verify", "--strict", str(self.app)],
                                capture_output=True, text=True, check=False)
        self.assertEqual(verify.returncode, 0, verify.stderr)


if __name__ == "__main__":
    unittest.main()
