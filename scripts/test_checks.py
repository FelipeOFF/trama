"""The workspace checks script, run against a fake `cargo` in a temporary repository.

The script runs `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D
warnings` and `cargo nextest run --workspace` once per git tree: a later call on a tree that
already passed only reports the earlier pass.
"""

import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent

FAKE_CARGO = """#!/bin/sh
printf '%s\\n' "$*" >> "$FAKE_LOG"
if [ -n "${FAKE_FAIL:-}" ] && [ "$1" = "$FAKE_FAIL" ]; then
    exit 3
fi
if [ -n "${FAKE_EDIT:-}" ] && [ "$1" = nextest ]; then
    printf 'changed\\n' >> tracked.txt
fi
"""

CHECKS = [
    "fmt --all --check",
    "clippy --workspace --all-targets -- -D warnings",
    "nextest run --workspace",
]


class ChecksTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        base = Path(self.directory.name).resolve()
        self.root = base / "repo"
        (self.root / "scripts").mkdir(parents=True)
        shutil.copy(SCRIPTS / "checks.sh", self.root / "scripts")
        (self.root / ".gitignore").write_text("target/\n")
        (self.root / "tracked.txt").write_text("one\n")
        bin_dir = base / "bin"
        bin_dir.mkdir()
        cargo = bin_dir / "cargo"
        cargo.write_text(FAKE_CARGO)
        cargo.chmod(0o755)
        self.log = base / "cargo.log"
        self.env = {
            "PATH": f"{bin_dir}:/usr/bin:/bin",
            "HOME": str(base),
            "FAKE_LOG": str(self.log),
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_CONFIG_NOSYSTEM": "1",
        }
        self.git("init", "-q")
        self.commit("first")

    def tearDown(self):
        self.directory.cleanup()

    def git(self, *args):
        subprocess.run(
            ["git", "-c", "user.name=t", "-c", "user.email=t@example.com", *args],
            cwd=self.root, env=self.env, check=True, capture_output=True,
        )

    def commit(self, message):
        self.git("add", "-A")
        self.git("commit", "-q", "--no-verify", "-m", message)

    def run_checks(self, **extra):
        self.log.unlink(missing_ok=True)
        return subprocess.run(
            ["sh", "scripts/checks.sh"], cwd=self.root, env={**self.env, **extra},
            capture_output=True, text=True,
        )

    def calls(self):
        return self.log.read_text().splitlines() if self.log.exists() else []

    def test_a_clean_tree_runs_the_three_checks_in_order(self):
        result = self.run_checks()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.calls(), CHECKS)

    def test_a_tree_that_passed_does_not_run_again(self):
        self.run_checks()
        result = self.run_checks()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.calls(), [])
        self.assertIn("já passou", result.stdout)

    def test_a_new_commit_runs_the_checks_again(self):
        self.run_checks()
        (self.root / "tracked.txt").write_text("two\n")
        self.commit("second")
        self.run_checks()
        self.assertEqual(self.calls(), CHECKS)

    def test_a_dirty_tree_runs_the_checks_and_leaves_no_pass(self):
        (self.root / "tracked.txt").write_text("edited\n")
        self.assertEqual(self.run_checks().returncode, 0)
        self.git("checkout", "--", "tracked.txt")
        self.run_checks()
        self.assertEqual(self.calls(), CHECKS)

    def test_an_untracked_file_counts_as_dirty(self):
        (self.root / "new.rs").write_text("fn main() {}\n")
        self.run_checks()
        self.run_checks()
        self.assertEqual(self.calls(), CHECKS)

    def test_a_failing_check_stops_the_run_and_leaves_no_pass(self):
        result = self.run_checks(FAKE_FAIL="clippy")
        self.assertEqual(result.returncode, 3)
        self.assertEqual(self.calls(), CHECKS[:2])
        self.run_checks()
        self.assertEqual(self.calls(), CHECKS)

    def test_force_runs_the_checks_on_a_tree_that_passed(self):
        self.run_checks()
        self.run_checks(CHECKS_FORCE="1")
        self.assertEqual(self.calls(), CHECKS)

    def test_a_tree_that_changed_during_the_run_leaves_no_pass(self):
        self.run_checks(FAKE_EDIT="1")
        self.git("checkout", "--", "tracked.txt")
        self.run_checks()
        self.assertEqual(self.calls(), CHECKS)


if __name__ == "__main__":
    unittest.main()
