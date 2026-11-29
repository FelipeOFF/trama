"""Git isolation when a test subprocess discards the setup script's GIT_* variables."""

import os
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent


class NextestGitConfigTests(unittest.TestCase):
    def test_git_ignores_the_runner_config_but_reads_the_fixture_home(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            runner = root / "runner"
            fixture = root / "fixture"
            runner.mkdir()
            fixture.mkdir()
            (runner / ".gitconfig").write_text("[user]\nname = Runner\n")
            (fixture / ".gitconfig").write_text("[user]\nname = Fixture\n")
            system = root / "system.gitconfig"
            system.write_text("[user]\nname = System\n")
            nextest_env = root / "nextest.env"
            subprocess.run(
                ["sh", SCRIPTS / "nextest_git_config.sh"], cwd=root, check=True,
                env={"HOME": str(runner), "PATH": os.defpath, "NEXTEST_ENV": str(nextest_env)},
            )
            inherited = dict(line.split("=", 1) for line in nextest_env.read_text().splitlines()
                             if not line.startswith("GIT_"))

            def read_name(home):
                return subprocess.run(
                    ["git", "config", "--get", "user.name"], cwd=root,
                    env={**inherited, "HOME": str(home), "GIT_CONFIG_SYSTEM": str(system)},
                    capture_output=True, text=True,
                )

            self.assertEqual(read_name(runner).returncode, 1)
            self.assertEqual(read_name(fixture).stdout.strip(), "Fixture")
