"""The macOS app install script, run against a fake `cargo`: no release build happens.

Each test copies the script and its bundle files into a temporary repository with its own
`Cargo.toml`, puts a fake `cargo` and a fake `open` first on the `PATH`, and points `HOME` at a
temporary folder, so the install lands in a throwaway `~/Applications`.
"""

import plistlib
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent

FAKE_CARGO = """#!/bin/sh
# Records its arguments and leaves a signed Mach-O where cargo would leave the app.
printf '%s\\n' "$*" >> "$FAKE_LOG/cargo"
mkdir -p "${CARGO_TARGET_DIR:-target}/release"
cp "$FAKE_BINARY" "${CARGO_TARGET_DIR:-target}/release/trama-app"
"""

FAKE_OPEN = """#!/bin/sh
printf '%s\\n' "$*" >> "$FAKE_LOG/open"
"""


@unittest.skipUnless(sys.platform == "darwin", "the app bundle is macOS only")
class InstallAppTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        base = Path(self.directory.name)
        self.root = base / "repo"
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
        for name, body in (("cargo", FAKE_CARGO), ("open", FAKE_OPEN)):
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
        }
        self.app = self.home / "Applications" / "Trama.app"

    def tearDown(self):
        self.directory.cleanup()

    def install(self, cwd=None, **env):
        return subprocess.run(["/bin/sh", str(self.root / "scripts" / "install_app.sh")],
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
        self.assertEqual(self.cargo_calls(),
                         ["build --release --locked -p trama-app --bin trama-app"])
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
        self.assertTrue((self.root / "build" / "app" / "Trama.app").is_dir())
        self.assertFalse((self.root / "target").exists())
        self.assertTrue((self.app / "Contents" / "MacOS" / "trama-app").exists())

    def test_stops_before_the_build_when_the_disk_lacks_space(self):
        result = self.install(TRAMA_APP_MIN_FREE_GIB="1000000")

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("the release build needs 1000000 GiB", result.stderr)
        self.assertEqual(self.cargo_calls(), [])
        self.assertFalse(self.app.exists())


if __name__ == "__main__":
    unittest.main()
