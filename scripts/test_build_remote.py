"""O script de build do trama-remote, conferido com um `cargo` falso: nada compila."""

import os
import stat
import tempfile
import unittest
from pathlib import Path

import build_remote


class FakeCargo:
    """Grava cada comando e deixa um binário onde o cargo deixaria."""

    def __init__(self, root):
        self.root = root
        self.commands = []

    def __call__(self, argv, cwd, check):
        self.commands.append((argv, cwd, check))
        triple = argv[argv.index("--target") + 1]
        profile = argv[argv.index("--profile") + 1]
        built = self.root / "target" / triple / build_remote.profile_dir(profile)
        built.mkdir(parents=True, exist_ok=True)
        (built / "trama-remote").write_text(f"binário de {triple}")


class BuildRemoteTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.root = Path(self.directory.name)
        self.cargo = FakeCargo(self.root)

    def tearDown(self):
        self.directory.cleanup()

    def test_linux_vai_pelo_zigbuild_e_o_macos_pelo_build_num_mac(self):
        out = self.root / "target" / "release"
        written = build_remote.build(out, run=self.cargo, root=self.root, host="Darwin")

        commands = [argv for argv, _, _ in self.cargo.commands]
        self.assertEqual(commands, [
            ["cargo", "zigbuild", "--locked", "-p", "trama-remote", "--bin", "trama-remote",
             "--target", "x86_64-unknown-linux-musl", "--profile", "release"],
            ["cargo", "zigbuild", "--locked", "-p", "trama-remote", "--bin", "trama-remote",
             "--target", "aarch64-unknown-linux-musl", "--profile", "release"],
            ["cargo", "build", "--locked", "-p", "trama-remote", "--bin", "trama-remote",
             "--target", "aarch64-apple-darwin", "--profile", "release"],
            ["cargo", "build", "--locked", "-p", "trama-remote", "--bin", "trama-remote",
             "--target", "x86_64-apple-darwin", "--profile", "release"],
        ])
        self.assertTrue(all(cwd == self.root and check for _, cwd, check in self.cargo.commands))
        self.assertEqual([path.name for path in written], [
            "trama-remote-linux-x86_64", "trama-remote-linux-aarch64",
            "trama-remote-macos-aarch64", "trama-remote-macos-x86_64"])
        linux = out / "trama-remote-linux-x86_64"
        self.assertEqual(linux.read_text(), "binário de x86_64-unknown-linux-musl")
        self.assertTrue(os.stat(linux).st_mode & stat.S_IXUSR)

    def test_fora_do_mac_o_macos_tambem_vai_pelo_zigbuild(self):
        build_remote.build(self.root / "out", only=["macos-aarch64"], run=self.cargo,
                           root=self.root, host="Linux")

        [(argv, _, _)] = self.cargo.commands
        self.assertEqual(argv[:2], ["cargo", "zigbuild"])
        self.assertIn("aarch64-apple-darwin", argv)

    def test_o_perfil_dev_le_de_debug_e_uma_plataforma_desconhecida_e_recusada(self):
        out = self.root / "out"
        build_remote.build(out, profile="dev", only=["linux-aarch64"], run=self.cargo,
                           root=self.root, host="Darwin")
        self.assertEqual((out / "trama-remote-linux-aarch64").read_text(),
                         "binário de aarch64-unknown-linux-musl")
        with self.assertRaises(SystemExit):
            build_remote.build(out, only=["linux-riscv64"], run=self.cargo, root=self.root)
        self.assertEqual(len(self.cargo.commands), 1)

    def test_a_pasta_padrao_e_a_do_trama_do_mesmo_perfil(self):
        calls = []

        def fake_build(out, profile, only):
            calls.append((out, profile, only))
            return []

        original = build_remote.build
        build_remote.build = fake_build
        try:
            self.assertEqual(build_remote.main(["--profile", "dev"]), 0)
            build_remote.main(["--out", str(self.root), "--only", "linux-x86_64"])
        finally:
            build_remote.build = original
        self.assertEqual(calls, [
            (build_remote.ROOT / "target" / "debug", "dev", None),
            (self.root, "release", ["linux-x86_64"]),
        ])


if __name__ == "__main__":
    unittest.main()
