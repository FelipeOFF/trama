"""Regressões do portão: diff, denominador e identificação de falhas."""

import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
import subprocess
from types import SimpleNamespace
from unittest.mock import patch

import quality


class QualityTests(unittest.TestCase):
    def test_a_lista_de_variaveis_locais_vem_do_git(self):
        inherited = {"GIT_FUTURE_LOCAL": "remove", "GIT_TERMINAL_PROMPT": "0"}
        with patch.object(quality.subprocess, "check_output",
                          return_value="GIT_FUTURE_LOCAL\n") as query:
            self.assertEqual(quality.command_env(["cargo"], inherited),
                             {"GIT_TERMINAL_PROMPT": "0"})
        query.assert_called_once_with(
            ["git", "rev-parse", "--local-env-vars"], cwd=quality.ROOT, text=True)
        self.assertEqual(inherited["GIT_FUTURE_LOCAL"], "remove")

    def test_comandos_externos_nao_herdam_variaveis_locais_do_git(self):
        local = subprocess.check_output(
            ["git", "rev-parse", "--local-env-vars"], text=True).splitlines()
        inherited = os.environ | {
            "GIT_INDEX_FILE": ".git/index",
            "GIT_DIR": "/repository-from-hook",
            "GIT_WORK_TREE": "/worktree-from-hook",
            "GIT_TERMINAL_PROMPT": "0",
            "CARGO_BUILD_JOBS": "2",
        }
        command = [sys.executable, "-c",
                   "import json, os; print(json.dumps(dict(os.environ)))"]
        with tempfile.TemporaryDirectory() as directory, \
                patch.object(quality, "ROOT", Path(directory)), \
                patch.dict(os.environ, inherited, clear=True):
            explicit = inherited | {"TMPDIR": directory}
            for mode in ("capture", "run", "run_with_env"):
                with self.subTest(mode=mode):
                    if mode == "capture":
                        child = json.loads(quality.capture(*command))
                    else:
                        log = Path(directory) / "child.log"
                        env = explicit if mode == "run_with_env" else None
                        self.assertEqual(quality.run(command, log, env=env), 0)
                        child = json.loads(log.read_text())
                    self.assertFalse(set(local) & child.keys())
                    self.assertEqual(child["GIT_TERMINAL_PROMPT"], "0")
                    self.assertEqual(child["CARGO_BUILD_JOBS"], "2")
                    if mode == "run_with_env":
                        self.assertEqual(child["TMPDIR"], directory)
            self.assertEqual(dict(os.environ), inherited)
            self.assertEqual(explicit, inherited | {"TMPDIR": directory})

    def test_git_preserva_o_indice_temporario_do_hook(self):
        local = subprocess.check_output(
            ["git", "rev-parse", "--local-env-vars"], text=True).splitlines()
        clean = {key: value for key, value in os.environ.items() if key not in local}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)

            def git(*args, env=clean):
                return subprocess.check_output(["git", *args], cwd=root, env=env, text=True).strip()

            git("init", "-q")
            (root / "normal.txt").write_text("normal\n")
            (root / "partial.txt").write_text("partial\n")
            git("add", "normal.txt")
            normal_tree = git("write-tree")
            hook = clean | {"GIT_INDEX_FILE": str(root / "temporary-index")}
            git("add", "partial.txt", env=hook)
            hook_tree = git("write-tree", env=hook)
            self.assertNotEqual(normal_tree, hook_tree)

            with patch.object(quality, "ROOT", root), patch.dict(os.environ, hook, clear=True):
                self.assertEqual(quality.capture("git", "write-tree"), hook_tree)
                self.assertEqual(quality.capture("git", "diff", "--cached", "--name-only"),
                                 "partial.txt")
                log = root / "git.log"
                self.assertEqual(quality.run(["git", "ls-files"], log), 0)
                self.assertEqual(log.read_text().strip(), "partial.txt")
            self.assertEqual(git("write-tree"), normal_tree)

    def test_diff_conta_so_linhas_do_lado_novo_inclusive_arquivo_adicionado(self):
        diff = """diff --git a/a b/a
+++ b/crates/trama-core/src/a.rs
@@ -2,4 +2,0 @@
@@ -9 +5,2 @@
+++ b/crates/trama-db/src/novo.rs
@@ -0,0 +1,3 @@
+++ /dev/null
@@ -1 +0,0 @@
"""
        self.assertEqual(quality.changed_lines(diff), {
            "crates/trama-core/src/a.rs": {5, 6},
            "crates/trama-db/src/novo.rs": {1, 2, 3},
        })

    def test_cobertura_exclui_testes_e_une_instanciacoes_da_mesma_linha(self):
        text = f"""SF:{quality.ROOT}/crates/trama-core/src/a.rs
DA:1,0
DA:2,4
end_of_record
SF:{quality.ROOT}/crates/trama-core/src/a.rs
DA:1,2
DA:3,0
end_of_record
SF:{quality.ROOT}/crates/trama-core/src/a_tests.rs
DA:1,100
SF:{quality.ROOT}/crates/trama-core/tests/ignorado.rs
DA:1,0
"""
        lines = quality.lcov_lines(text)
        self.assertEqual(lines, {"crates/trama-core/src/a.rs": {1: 2, 2: 4, 3: 0}})
        stats, missing = quality.coverage_stats(lines)
        self.assertEqual(stats["trama-core"], [2, 3])
        self.assertEqual(missing, ["crates/trama-core/src/a.rs:3"])
        changed, _ = quality.coverage_stats(lines, {"crates/trama-core/src/a.rs": {3, 4}})
        self.assertEqual(changed["trama-core"], [0, 1])

    def test_cobertura_contabiliza_crate_novo_no_workspace(self):
        stats, missing = quality.coverage_stats({
            "crates/trama-acp/src/lib.rs": {1: 1, 2: 0},
        })
        self.assertEqual(stats["trama-acp"], [1, 2])
        self.assertEqual(missing, ["crates/trama-acp/src/lib.rs:2"])

    def test_workspace_descobre_crates_e_preserva_a_prioridade_da_mutacao(self):
        metadata = {
            "workspace_members": ["acp", "core"],
            "packages": [
                {"id": "acp", "name": "trama-acp",
                 "manifest_path": str(quality.ROOT / "crates/trama-acp/Cargo.toml")},
                {"id": "dependency", "name": "dependency", "manifest_path": "/cache/Cargo.toml"},
                {"id": "core", "name": "trama-core",
                 "manifest_path": str(quality.ROOT / "crates/trama-core/Cargo.toml")},
            ],
        }
        with patch.object(quality, "capture", return_value=json.dumps(metadata)):
            graph = quality.workspace_graph(quality.workspace_metadata())
        self.assertEqual(quality.ordered(graph), ("trama-core", "trama-acp"))

    def test_grafo_liga_dependencias_internas_normais_de_build_e_de_dev(self):
        crate = str(quality.ROOT / "crates")
        metadata = {
            "workspace_members": ["core", "db", "runtime", "cli"],
            "packages": [
                {"id": "core", "name": "trama-core",
                 "manifest_path": f"{crate}/trama-core/Cargo.toml", "dependencies": [
                     {"name": "serde", "kind": None},
                 ]},
                {"id": "db", "name": "trama-db",
                 "manifest_path": f"{crate}/trama-db/Cargo.toml", "dependencies": [
                     {"name": "trama-core", "kind": None, "path": f"{crate}/trama-core"},
                     {"name": "fora", "kind": None, "path": "/outro/repositorio/fora"},
                 ]},
                {"id": "runtime", "name": "trama-runtime",
                 "manifest_path": f"{crate}/trama-runtime/Cargo.toml", "dependencies": [
                     {"name": "trama-db", "kind": "dev", "path": f"{crate}/trama-db"},
                     {"name": "trama-runtime", "kind": "dev", "path": f"{crate}/trama-runtime"},
                 ]},
                {"id": "cli", "name": "trama-cli",
                 "manifest_path": f"{crate}/trama-cli/Cargo.toml", "dependencies": [
                     {"name": "trama-runtime", "kind": "build", "path": f"{crate}/trama-runtime"},
                 ]},
            ],
        }
        self.assertEqual(quality.workspace_graph(metadata), {
            "trama-core": set(),
            "trama-db": {"trama-core"},
            "trama-runtime": {"trama-db"},
            "trama-cli": {"trama-runtime"},
        })

    def test_dependentes_sao_transitivos_e_incluem_os_proprios_crates(self):
        graph = {"trama-core": set(), "trama-db": {"trama-core"},
                 "trama-runtime": {"trama-db"}, "trama-cli": {"trama-runtime"},
                 "trama-jev": set()}
        self.assertEqual(quality.dependents(graph, {"trama-db"}),
                         {"trama-db", "trama-runtime", "trama-cli"})
        self.assertEqual(quality.dependents(graph, {"trama-jev"}), {"trama-jev"})
        self.assertEqual(quality.dependents(graph, set()), set())

    def test_varredura_acha_include_e_path_fora_do_crate(self):
        sources = [
            ("trama-runtime", "crates/trama-runtime", "crates/trama-runtime/src/settings/schema.rs",
             'pub const SCHEMA: &str = include_str!("../../../../settings.schema.json");\n'),
            ("trama-runtime", "crates/trama-runtime", "crates/trama-runtime/src/tools/doc.rs",
             'const D: &str = include_str! ( "../../../../docs/settings.md" );\n'
             'const B: &[u8] = include_bytes!("../../../../docs/logo.png");\n'),
            ("trama-cli", "crates/trama-cli", "crates/trama-cli/tests/common/mod.rs",
             '#[path = "../../../trama-llm/tests/common/keys.rs"]\nmod keys;\n'),
            ("trama-db", "crates/trama-db", "crates/trama-db/src/migrate.rs",
             'sql: include_str!("../migrations/0001_base.sql"),\n'
             '#[path = "migrate_tests.rs"]\nmod tests;\n'),
        ]
        self.assertEqual(quality.embedded_links(sources), {
            "settings.schema.json": {"trama-runtime"},
            "docs/settings.md": {"trama-runtime"},
            "docs/logo.png": {"trama-runtime"},
            "crates/trama-llm/tests/common/keys.rs": {"trama-cli"},
        })

    def test_varredura_resolve_caminhos_a_partir_do_manifest_dir(self):
        text = '''
fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}
fn read() {
    fs::read_to_string(repository().join("settings.schema.json")).unwrap();
    fs::read_to_string(repository().join("docs/settings.md")).unwrap();
    let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/fixture.json");
}
'''
        links = quality.source_links("crates/trama-runtime",
                                     "crates/trama-runtime/tests/settings_schema.rs", text)
        self.assertTrue({"settings.schema.json", "docs/settings.md", "docs/fixture.json"} <= links)
        self.assertNotIn("", links)
        self.assertFalse(any(link in ("crates", ".") for link in links))

    def test_varredura_sem_manifest_dir_so_le_caminhos_relativos_ao_crate(self):
        text = ('fn f() { fs::read("../../docs/research/a.json"); let x = "settings.schema.json"; }\n'
                'fn g() { fs::read("../../../../etc/passwd"); fs::read("../trama-core/src/lib.rs"); }\n')
        links = quality.source_links("crates/trama-db", "crates/trama-db/tests/a.rs", text)
        self.assertEqual(links, {"docs/research/a.json", "crates/trama-core/src/lib.rs"})

    def test_varredura_ignora_comentarios_e_nao_se_perde_em_strings(self):
        text = r'''
//! O mesmo arquivo entra, por `#[path]`, nos crates de ponte.
// include_str!("../../../README.md")
/* #[path = "../../../CLAUDE.md"] mod x; */
const URL: &str = "https://exemplo.dev/a//b";
const ASPAS: char = '"';
const ESCAPADA: &str = "um \" e um //";
const CRU: &str = r#"include_str!("../../../CONTEXT.md")"#;
const DOC: &str = include_str!("../../../docs/a.md");
fn f<'a>(x: &'a str) -> &'a str { x }
'''
        links = quality.source_links("crates/trama-core", "crates/trama-core/src/lib.rs", text)
        self.assertEqual(links, {"docs/a.md"})

    def test_varredura_le_os_arquivos_rs_de_cada_crate(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "crates/trama-core/src/lib.rs"
            source.parent.mkdir(parents=True)
            source.write_text('const A: &str = include_str!("../../../docs/a.md");\n')
            (root / "crates/trama-core/src/nota.md").write_text('include_str!("../../../b.md")\n')
            with patch.object(quality, "ROOT", root):
                self.assertEqual(quality.embedded_links(quality.crate_sources(["trama-core"])),
                                 {"docs/a.md": {"trama-core"}})

    def _scope(self, staged, force=None):
        graph = {"trama-core": set(), "trama-db": {"trama-core"},
                 "trama-llm": {"trama-core"}, "trama-runtime": {"trama-db", "trama-llm"},
                 "trama-cli": {"trama-runtime", "trama-llm"}, "trama-jev": set()}
        links = {"settings.schema.json": {"trama-runtime"},
                 "docs/settings.md": {"trama-runtime"},
                 "crates/trama-llm/tests/common/keys.rs": {"trama-cli"},
                 "Cargo.lock": {"trama-jev"}}
        return quality.validation_scope(staged, graph, links, force)

    def test_escopo_classifica_cada_tipo_de_arquivo(self):
        documentation = ["docs/adr/0001.md", "docs/grill/m4b.md", "docs/research/a.json",
                         "docs/tickets/t.json", "README.md", "CLAUDE.md", "CONTEXT.md",
                         "GLOSSARY.md", "docs/plan-m1.md"]
        gate = ["scripts/quality.py", "scripts/test_quality.py", ".githooks/pre-commit"]
        agent = [".autospec/config.yml", ".autospec/constitution.yaml",
                 ".claude/skills/autospec.plan/SKILL.md", ".agents/skills/autospec-plan/SKILL.md"]
        workspace = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "rust-toolchain",
                     ".cargo/config.toml", "clippy.toml", "rustfmt.toml", ".rustfmt.toml",
                     "LICENSE", ".gitignore", "crates/trama-novo/src/lib.rs", "crates/x"]
        cases = [
            (["crates/trama-db/src/a.rs"], {
                "trama-db": {"tocado": ["crates/trama-db/src/a.rs"]},
                "trama-runtime": {"dependente de": ["trama-db"]},
                "trama-cli": {"dependente de": ["trama-runtime"]}}),
            (["crates/trama-jev/tests/a.rs", "crates/trama-jev/README.md"], {
                "trama-jev": {"tocado": ["crates/trama-jev/tests/a.rs",
                                         "crates/trama-jev/README.md"]}}),
            (["docs/settings.md"], {
                "trama-runtime": {"arquivo embutido": ["docs/settings.md"]},
                "trama-cli": {"dependente de": ["trama-runtime"]}}),
            (["crates/trama-llm/tests/common/keys.rs"], {
                "trama-llm": {"tocado": ["crates/trama-llm/tests/common/keys.rs"]},
                "trama-cli": {"arquivo embutido": ["crates/trama-llm/tests/common/keys.rs"],
                              "dependente de": ["trama-llm", "trama-runtime"]},
                "trama-runtime": {"dependente de": ["trama-llm"]}}),
            (documentation + gate + agent, {}),
            ([], {}),
        ]
        for staged, crates in cases:
            with self.subTest(staged=staged):
                scope = self._scope(staged)
                self.assertEqual(scope["workspace"], [])
                self.assertEqual(scope["crates"], crates)
        scope = self._scope(documentation + gate + agent)
        self.assertEqual(scope["documentação"], documentation)
        self.assertEqual(scope["portão"], gate)
        self.assertEqual(scope["agente"], agent)
        for path in workspace:
            with self.subTest(path=path):
                scope = self._scope(["crates/trama-core/src/a.rs", path])
                self.assertEqual(scope["workspace"], [path])
                self.assertIsNone(quality.scope_targets(scope))

    def test_escopo_ordena_os_crates_e_aceita_workspace_forcado(self):
        scope = self._scope(["crates/trama-jev/src/a.rs", "crates/trama-core/src/a.rs"])
        self.assertEqual(quality.scope_targets(scope),
                         ("trama-core", "trama-db", "trama-llm", "trama-cli", "trama-jev",
                          "trama-runtime"))
        self.assertEqual(quality.scope_targets(self._scope(["README.md"])), ())
        forced = self._scope(["README.md"], "QUALITY_SCOPE=workspace")
        self.assertEqual(forced["workspace"], ["QUALITY_SCOPE=workspace"])
        self.assertIsNone(quality.scope_targets(forced))

    def test_escopo_vem_do_modo_e_da_variavel_quality_scope(self):
        graph = {"trama-core": set(), "trama-db": {"trama-core"}}
        sources = [("trama-db", "crates/trama-db", "crates/trama-db/src/a.rs",
                    'include_str!("../../../docs/a.md")')]
        with patch.object(quality, "staged_files", return_value=["docs/a.md"]), \
                patch.object(quality, "crate_sources", return_value=sources):
            automatic = quality.scope_for("commit", graph, {})
            self.assertEqual(automatic["crates"], {"trama-db": {"arquivo embutido": ["docs/a.md"]}})
            self.assertEqual(quality.scope_for("commit", graph, {"QUALITY_SCOPE": ""}), automatic)
            self.assertEqual(quality.scope_for("commit", graph, {"QUALITY_SCOPE": "workspace"})
                             ["workspace"], ["QUALITY_SCOPE=workspace"])
            self.assertEqual(quality.scope_for("full", graph, {})["workspace"], ["modo full"])
            with self.assertRaisesRegex(quality.GateError, "QUALITY_SCOPE"):
                quality.scope_for("commit", graph, {"QUALITY_SCOPE": "crates"})

    def test_escopo_descreve_crates_e_motivos(self):
        lines = quality.scope_lines(self._scope(["docs/settings.md", "README.md", "scripts/a.py"]))
        self.assertEqual(lines, [
            "Escopo: 2 crates.",
            "  trama-cli: dependente de trama-runtime",
            "  trama-runtime: arquivo embutido docs/settings.md",
            "  Só documentação: README.md",
            "  Portão (testes Python): scripts/a.py",
        ])
        self.assertEqual(quality.scope_lines(self._scope(["README.md"]))[0],
                         "Escopo: nenhum crate afetado; clippy e llvm-cov ficam de fora.")
        many = [f"crates/x{index}" for index in range(7)]
        self.assertEqual(quality.scope_lines(self._scope(many)),
                         ["Escopo: workspace inteiro (crates/x0, crates/x1, crates/x2, "
                          "crates/x3, crates/x4 e mais 2)."])

    def test_selecao_de_pacotes(self):
        self.assertEqual(quality.package_args(None), ["--workspace"])
        self.assertEqual(quality.package_args(("trama-core", "trama-db")),
                         ["-p", "trama-core", "-p", "trama-db"])

    def _fake_run(self, commands, failing=()):
        def run(command, log, **_):
            commands.append(command)
            if any(owner in command for owner in failing):
                log.write_text("error: could not compile\n")
                return 101
            summary = "     Summary [   1.000s] 3 tests run: 3 passed, 1 skipped\n"
            if command[1:3] == ["llvm-cov", "nextest"] and "--output-path" in command:
                output = Path(command[command.index("--output-path") + 1])
                output.write_text("SF:crates/trama-db/src/a.rs\nDA:1,1\nDA:2,1\n"
                                  "SF:crates/trama-core/src/b.rs\nDA:1,0\n")
                log.write_text(summary)
            elif command[1:3] == ["nextest", "run"]:
                log.write_text(summary)
            else:
                log.write_text("")
            return 0
        return run

    def test_crates_afetados_rodam_clippy_e_cobertura_so_neles(self):
        commands = []
        with tempfile.TemporaryDirectory() as directory, \
                patch.object(quality, "run", self._fake_run(commands)):
            out = Path(directory)
            diff = out / "staged.diff"
            diff.write_text("+++ b/crates/trama-db/src/a.rs\n@@ -1 +1,2 @@\n")
            report = {"falhas": [], "lints": []}
            self.assertEqual(quality.crate_checks("commit", out, diff, report, ("trama-db",)), 0)
        self.assertEqual(commands[0][:5], ["cargo", "clippy", "-p", "trama-db", "--all-targets"])
        self.assertEqual(commands[1][:5], ["cargo", "llvm-cov", "nextest", "-p", "trama-db"])
        self.assertFalse(any("--workspace" in command for command in commands))
        self.assertEqual(report["cobertura"], {"trama-db": [2, 2]})
        self.assertEqual(report["cobertura_diff"], {"trama-db": [2, 2]})
        self.assertEqual(report["testes"]["aprovados"], 3)
        self.assertEqual(report["falhas"], [])

    def test_cobertura_dos_crates_afetados_reprova_abaixo_de_90(self):
        commands = []
        with tempfile.TemporaryDirectory() as directory, \
                patch.object(quality, "run", self._fake_run(commands)):
            out = Path(directory)
            diff = out / "staged.diff"
            diff.write_text("")
            report = {"falhas": [], "lints": []}
            quality.crate_checks("commit", out, diff, report, ("trama-db", "trama-core"))
        self.assertEqual(commands[1][:7],
                         ["cargo", "llvm-cov", "nextest", "-p", "trama-db", "-p", "trama-core"])
        self.assertEqual(report["cobertura"], {"trama-db": [2, 2], "trama-core": [0, 1]})
        self.assertEqual(report["falhas"], ["cobertura dos crates afetados < 90%"])

    def test_cobertura_desde_a_base_reprova_com_o_nome_da_base(self):
        commands = []
        with tempfile.TemporaryDirectory() as directory, \
                patch.object(quality, "run", self._fake_run(commands)):
            out = Path(directory)
            diff = out / "base.diff"
            diff.write_text("+++ b/crates/trama-core/src/b.rs\n@@ -0,0 +1 @@\n")
            report = {"falhas": [], "lints": []}
            quality.crate_checks("commit", out, diff, report, ("trama-db", "trama-core"), None,
                                 None, {"estado": "medida", "base": "feat/integracao",
                                        "merge-base": "abc123", "com": ["HEAD"]})
        self.assertEqual(commands[1][:3], ["cargo", "llvm-cov", "nextest"])
        self.assertEqual(report["cobertura_diff"], {"trama-db": [0, 0], "trama-core": [0, 1]})
        self.assertEqual(report["falhas"], ["cobertura dos crates afetados < 90%",
                                            "cobertura desde feat/integracao < 90%"])

    def test_workspace_inteiro_mantem_as_flags_de_hoje(self):
        commands = []
        with tempfile.TemporaryDirectory() as directory, \
                patch.object(quality, "run", self._fake_run(commands)), \
                patch.object(quality, "CRATES", ("trama-core", "trama-db")):
            out = Path(directory)
            diff = out / "staged.diff"
            diff.write_text("")
            report = {"falhas": [], "lints": []}
            quality.crate_checks("full", out, diff, report, None)
        self.assertEqual(commands[0], ["cargo", "clippy", "--workspace", "--all-targets", "--locked",
                                       "--message-format=json", "--", "-D", "warnings",
                                       "--cap-lints", "warn"])
        self.assertEqual(commands[1], ["cargo", "llvm-cov", "nextest", "--workspace", "--locked",
                                       "--no-fail-fast", "--no-tests=warn", "--lcov",
                                       "--output-path", str(out / "coverage.lcov")])
        self.assertEqual(report["falhas"], ["cobertura workspace < 90%"])

    def _helper_workspace(self):
        package = lambda name, bins, tests: {
            "id": name, "name": name,
            "targets": [{"name": "lib", "kind": ["lib"]}]
            + [{"name": target, "kind": ["bin"]} for target in bins]
            + [{"name": target, "kind": ["test"]} for target in tests]}
        return {"workspace_members": ["trama-acp", "trama-cli", "trama-mcp"],
                "packages": [package("trama-acp", ["trama-acp-fake-agent"], ["cancel", "agent"]),
                             package("trama-cli", ["trama"], ["run"]),
                             package("trama-mcp", ["trama-mcp-fake-server"], ["servers"]),
                             package("serde", ["serde-bin"], ["serde"])]}

    def test_binarios_de_outro_crate_que_os_testes_do_escopo_sobem(self):
        binaries, tests = quality.workspace_binaries(self._helper_workspace())
        self.assertEqual(binaries, {"trama-acp-fake-agent": "trama-acp", "trama": "trama-cli",
                                    "trama-mcp-fake-server": "trama-mcp"})
        self.assertEqual(tests, {"trama-acp": "agent", "trama-cli": "run", "trama-mcp": "servers"})
        sources = [
            ("trama-cli", "crates/trama-cli", "crates/trama-cli/tests/common/agent.rs",
             '// O `trama-mcp-fake-server` fica ao lado.\n'
             'Path::new(env!("CARGO_BIN_EXE_trama")).with_file_name("trama-acp-fake-agent")'),
            ("trama-cli", "crates/trama-cli", "crates/trama-cli/src/output_tests.rs",
             'let path = "trama-mcp-fake-server";'),
            ("trama-cli", "crates/trama-cli", "crates/trama-cli/src/main.rs",
             'const NOME: &str = "trama-mcp-fake-server";'),
            ("trama-acp", "crates/trama-acp", "crates/trama-acp/tests/fake.rs",
             'let own = "trama-acp-fake-agent";'),
        ]
        self.assertEqual(quality.helper_binaries(("trama-cli",), binaries, sources),
                         {"trama-acp": ["trama-acp-fake-agent"],
                          "trama-mcp": ["trama-mcp-fake-server"]})
        self.assertEqual(quality.helper_binaries(("trama-acp", "trama-cli"), binaries, sources),
                         {"trama-mcp": ["trama-mcp-fake-server"]})
        self.assertEqual(quality.helper_binaries(None, binaries, sources), {})
        only_production = [source for source in sources if source[2].endswith("main.rs")]
        self.assertEqual(quality.helper_binaries(("trama-cli",), binaries, only_production), {})

    def test_binarios_que_os_fakes_incluidos_de_outro_crate_sobem(self):
        binaries = {"trama-remote": "trama-remote", "trama": "trama-cli"}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            common = root / "crates/trama-cli/tests/common"
            fakes = root / "crates/trama-environments/tests/common"
            common.mkdir(parents=True)
            fakes.mkdir(parents=True)
            (fakes / "fakes.rs").write_text('let remote = "trama-remote";\n')
            mod = ('#[path = "../../../trama-environments/tests/common/fakes.rs"]\n'
                   'pub mod fakes;\n#[path = "../../../nao/existe.rs"]\nmod sumiu;\n')
            (common / "mod.rs").write_text(mod)
            sources = [("trama-cli", "crates/trama-cli", "crates/trama-cli/tests/common/mod.rs", mod),
                       ("trama-cli", "crates/trama-cli", "crates/trama-cli/src/lib.rs",
                        '#[path = "../../trama-environments/tests/common/fakes.rs"]\nmod x;')]
            found = list(quality.included_modules(sources, root=root))
            self.assertEqual([path for _, _, path, _ in found],
                             ["crates/trama-cli/tests/common/mod.rs", "crates/trama-cli/src/lib.rs",
                              "crates/trama-environments/tests/common/fakes.rs"])
            self.assertEqual(found[2][0], "trama-cli")
            self.assertEqual(quality.helper_binaries(("trama-cli",), binaries, found),
                             {"trama-remote": ["trama-remote"]})
            self.assertEqual(quality.helper_binaries(("trama-cli",), binaries, sources), {})

    def test_os_binarios_de_outro_crate_compilam_antes_dos_testes_sem_rodar_os_testes_dele(self):
        commands = []
        helpers = {"trama-acp": ["trama-acp-fake-agent"], "trama-mcp": ["trama-mcp-fake-server"]}
        with tempfile.TemporaryDirectory() as directory, \
                patch.object(quality, "run", self._fake_run(commands)):
            out = Path(directory)
            diff = out / "staged.diff"
            diff.write_text("+++ b/crates/trama-db/src/a.rs\n@@ -1 +1,2 @@\n")
            report = {"falhas": [], "lints": []}
            self.assertEqual(quality.crate_checks(
                "commit", out, diff, report, ("trama-db",), helpers,
                {"trama-acp": "agent", "trama-mcp": "servers"}), 0)
        self.assertEqual(commands[0][:5], ["cargo", "clippy", "-p", "trama-db", "--all-targets"])
        self.assertEqual(commands[1:3], [
            ["cargo", "llvm-cov", "--no-report", "-p", "trama-acp", "--test", "agent",
             "--locked", "--", "--list"],
            ["cargo", "llvm-cov", "--no-report", "-p", "trama-mcp", "--test", "servers",
             "--locked", "--", "--list"],
        ])
        self.assertEqual(commands[3][:5], ["cargo", "llvm-cov", "nextest", "-p", "trama-db"])
        self.assertNotIn("trama-acp", commands[3])
        self.assertNotIn("--no-clean", commands[3])
        self.assertEqual(report["falhas"], [])

    def test_binario_de_outro_crate_que_nao_compila_reprova_sem_rodar_os_testes(self):
        commands = []
        with tempfile.TemporaryDirectory() as directory, \
                patch.object(quality, "run", self._fake_run(commands, failing=("trama-acp",))):
            out = Path(directory)
            diff = out / "staged.diff"
            diff.write_text("")
            report = {"falhas": [], "lints": []}
            self.assertEqual(quality.crate_checks(
                "commit", out, diff, report, ("trama-cli",), {"trama-acp": ["trama-acp-fake-agent"]},
                {"trama-acp": "agent"}), 1)
        self.assertEqual(len(commands), 2)
        self.assertEqual(report["falhas"], ["binários de teste de trama-acp"])
        self.assertIn("não executados", report["testes"])

    def test_cobertura_adiada_roda_os_testes_do_escopo_sem_instrumentacao(self):
        helpers = {"trama-acp": ["trama-acp-fake-agent"]}
        for targets, selection in ((("trama-db",), ["-p", "trama-db"]), (None, ["--workspace"])):
            commands = []
            with self.subTest(targets=targets), tempfile.TemporaryDirectory() as directory, \
                    patch.object(quality, "run", self._fake_run(commands)):
                out = Path(directory)
                report = {"falhas": [], "lints": []}
                self.assertEqual(quality.crate_checks(
                    "commit", out, out / "staged.diff", report, targets, helpers,
                    {"trama-acp": "agent"}, {"estado": "adiada"}), 0)
                self.assertEqual(commands[0][:2], ["cargo", "clippy"])
                self.assertEqual(commands[1:], [
                    ["cargo", "test", "-p", "trama-acp", "--test", "agent", "--locked", "--",
                     "--list"],
                    ["cargo", "nextest", "run", *selection, "--locked", "--no-fail-fast",
                     "--no-tests=warn"],
                ])
                self.assertFalse(any("llvm-cov" in command for command in commands))
                self.assertEqual(report["testes"], {"aprovados": 3, "ignorados": 1, "saída": 0})
                self.assertNotIn("cobertura", report)
                self.assertEqual(report["falhas"], [])

    def test_cobertura_adiada_reprova_teste_ou_binario_auxiliar_que_falha(self):
        cases = [
            # O fake reprova o comando que contém um destes argumentos.
            (("--no-fail-fast",), 101, ["testes"], 3),
            (("trama-acp",), 1, ["binários de teste de trama-acp"], 2),
        ]
        for failing, code, failures, runs in cases:
            commands = []
            with self.subTest(failing=failing), tempfile.TemporaryDirectory() as directory, \
                    patch.object(quality, "run", self._fake_run(commands, failing)):
                out = Path(directory)
                report = {"falhas": [], "lints": []}
                self.assertEqual(quality.crate_checks(
                    "commit", out, out / "staged.diff", report, ("trama-cli",),
                    {"trama-acp": ["trama-acp-fake-agent"]}, {"trama-acp": "agent"},
                    {"estado": "adiada"}), code)
                self.assertEqual(report["falhas"], failures)
                self.assertEqual(len(commands), runs)

    def test_resultado_da_suite_vem_do_resumo_do_nextest(self):
        cases = [
            ("     Summary [  12.345s] 2202 tests run: 2202 passed, 45 skipped\n", 2202, 45),
            ("     Summary [  60.001s] 12 tests run: 10 passed (1 slow), 2 failed, 3 skipped\n",
             10, 3),
            ("     Summary [   0.010s] 1 test run: 1 passed, 0 skipped\n", 1, 0),
            ("     Summary [   0.000s] 0 tests run: 0 passed, 4 skipped\n", 0, 4),
            # Um build que falha não chega ao resumo.
            ("error: could not compile `trama-db`\n", 0, 0),
        ]
        for text, passed, ignored in cases:
            with self.subTest(text=text), tempfile.TemporaryDirectory() as directory:
                log = Path(directory) / "testes.log"
                log.write_text("        PASS [   0.004s] trama-db::integration a::b\n" + text)
                self.assertEqual(quality.suite_results(log, 7),
                                 {"aprovados": passed, "ignorados": ignored, "saída": 7})

    def test_mutantes_rodam_os_testes_do_workspace_pelo_nextest(self):
        source, destination, diff = Path("/f"), Path("/o/trama-db"), Path("/o/staged.diff")
        command = quality.mutation_command(source, "trama-db", destination, diff, everything=False)
        self.assertEqual(command, [
            "cargo", "mutants", "--dir", "/f", "-p", "trama-db", "--test-workspace", "true",
            "--test-tool", "nextest", "--baseline", "skip", "--timeout", "120",
            "--build-timeout", "600", "--jobs", "2", "--output", "/o/trama-db",
            "--colors", "never", "--exclude", "**/*_tests.rs", "--in-diff", "/o/staged.diff"])
        self.assertNotIn("--in-diff", quality.mutation_command(source, "trama-db", destination,
                                                               diff, everything=True))

    def test_sem_crate_afetado_pula_clippy_e_cobertura(self):
        commands = []
        with tempfile.TemporaryDirectory() as directory, \
                patch.object(quality, "run", self._fake_run(commands)):
            out = Path(directory)
            report = {"falhas": [], "lints": []}
            self.assertIsNone(quality.crate_checks("commit", out, out / "staged.diff", report, ()))
        self.assertEqual(commands, [])
        self.assertEqual(report["testes"], "não executados: nenhum crate afetado")
        self.assertEqual(report["falhas"], [])

    def test_staged_de_um_merge_e_a_diferenca_para_o_primeiro_pai(self):
        local = subprocess.check_output(
            ["git", "rev-parse", "--local-env-vars"], text=True).splitlines()
        clean = {key: value for key, value in os.environ.items() if key not in local}
        clean |= {"GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@t", "GIT_COMMITTER_NAME": "t",
                  "GIT_COMMITTER_EMAIL": "t@t", "GIT_CONFIG_GLOBAL": os.devnull,
                  "GIT_CONFIG_NOSYSTEM": "1"}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)

            def git(*args):
                subprocess.run(["git", *args], cwd=root, env=clean, check=True,
                               capture_output=True)

            def write(path, text):
                (root / path).parent.mkdir(parents=True, exist_ok=True)
                (root / path).write_text(text)

            git("init", "-q", "-b", "main")
            write("README.md", "a\n")
            write("crates/trama-db/src/a.rs", "a\n")
            write("docs/velho.md", "a\n")
            git("add", ".")
            git("commit", "-qm", "base")
            git("checkout", "-qb", "lado")
            write("crates/trama-db/src/a.rs", "b\n")
            git("mv", "docs/velho.md", "docs/ação.md")
            git("commit", "-qam", "lado")
            git("checkout", "-q", "main")
            write("README.md", "b\n")
            git("commit", "-qam", "main")
            git("merge", "--no-ff", "--no-commit", "lado")
            with patch.object(quality, "ROOT", root), patch.dict(os.environ, clean, clear=True):
                self.assertEqual(sorted(quality.staged_files()),
                                 ["crates/trama-db/src/a.rs", "docs/ação.md", "docs/velho.md"])

    def _repository(self, directory):
        """Um repositório git temporário, isolado da configuração e do hook de quem roda."""
        local = subprocess.check_output(
            ["git", "rev-parse", "--local-env-vars"], text=True).splitlines()
        clean = {key: value for key, value in os.environ.items() if key not in local}
        clean |= {"GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@t", "GIT_COMMITTER_NAME": "t",
                  "GIT_COMMITTER_EMAIL": "t@t", "GIT_CONFIG_GLOBAL": os.devnull,
                  "GIT_CONFIG_NOSYSTEM": "1"}
        root = Path(directory)

        def git(*args):
            return subprocess.run(["git", *args], cwd=root, env=clean, check=True,
                                  capture_output=True, text=True).stdout.strip()

        def write(path, text):
            (root / path).parent.mkdir(parents=True, exist_ok=True)
            (root / path).write_text(text)

        git("init", "-q", "-b", "feat/integracao")
        write("README.md", "a\n")
        git("add", ".")
        git("commit", "-qm", "base")
        return root, clean, git, write

    def test_cobertura_vem_da_variavel_quality_coverage(self):
        with tempfile.TemporaryDirectory() as directory:
            root, clean, _, _ = self._repository(directory)
            with patch.object(quality, "ROOT", root), patch.dict(os.environ, clean, clear=True):
                self.assertEqual(quality.coverage_for("commit", {}), {"estado": "medida"})
                self.assertEqual(quality.coverage_for("commit", {"QUALITY_COVERAGE": ""}),
                                 {"estado": "medida"})
                self.assertEqual(quality.coverage_for("commit", {"QUALITY_COVERAGE": "defer"}),
                                 {"estado": "adiada"})
                for value in ("0", "skip", "DEFER"):
                    with self.subTest(value=value), \
                            self.assertRaisesRegex(quality.GateError,
                                                   f"QUALITY_COVERAGE={value}: .*defer"):
                        quality.coverage_for("commit", {"QUALITY_COVERAGE": value})
                with self.assertRaisesRegex(quality.GateError, "QUALITY_COVERAGE_BASE.*defer"):
                    quality.coverage_for("commit", {"QUALITY_COVERAGE": "defer",
                                                    "QUALITY_COVERAGE_BASE": "feat/integracao"})
                self.assertEqual(quality.coverage_for("full", {}), {"estado": "medida"})
                for variables in ({"QUALITY_COVERAGE": "defer"},
                                  {"QUALITY_COVERAGE_BASE": "feat/integracao"}):
                    with self.subTest(variables=variables), \
                            self.assertRaisesRegex(quality.GateError, "só valem no modo commit"):
                        quality.coverage_for("full", variables)

    def test_commit_de_merge_nunca_adia_a_cobertura(self):
        with tempfile.TemporaryDirectory() as directory:
            root, clean, git, write = self._repository(directory)
            git("checkout", "-qb", "ticket")
            write("crates/trama-db/src/a.rs", "a\n")
            git("add", ".")
            git("commit", "-qm", "ticket")
            git("checkout", "-q", "feat/integracao")
            write("docs/x.md", "x\n")
            git("add", ".")
            git("commit", "-qm", "outro ticket")
            git("checkout", "-q", "ticket")
            git("merge", "--no-ff", "--no-commit", "feat/integracao")
            with patch.object(quality, "ROOT", root), patch.dict(os.environ, clean, clear=True):
                with self.assertRaisesRegex(quality.GateError,
                                            "merge.*QUALITY_COVERAGE_BASE=feat/<integração>"):
                    quality.coverage_for("commit", {"QUALITY_COVERAGE": "defer"})
                self.assertEqual(quality.coverage_for("commit", {}), {"estado": "medida"})

    def test_base_da_cobertura_e_o_merge_base_da_ref_com_o_commit_em_preparo(self):
        with tempfile.TemporaryDirectory() as directory:
            root, clean, git, write = self._repository(directory)
            fork = git("rev-parse", "HEAD")
            git("checkout", "-qb", "ticket")
            write("crates/trama-db/src/a.rs", "a\n")
            git("add", ".")
            git("commit", "-qm", "ticket")
            git("checkout", "-q", "feat/integracao")
            write("docs/x.md", "x\n")
            git("add", ".")
            git("commit", "-qm", "outro ticket")
            tip = git("rev-parse", "HEAD")
            git("checkout", "-q", "ticket")
            base = {"QUALITY_COVERAGE_BASE": "feat/integracao"}
            with patch.object(quality, "ROOT", root), patch.dict(os.environ, clean, clear=True):
                self.assertEqual(quality.coverage_for("commit", base), {
                    "estado": "medida", "base": "feat/integracao", "merge-base": fork,
                    "com": ["HEAD"]})
                for ref in ("nao-existe", "--all", "feat/integracao:README.md"):
                    with self.subTest(ref=ref), \
                            self.assertRaisesRegex(quality.GateError,
                                                   f"QUALITY_COVERAGE_BASE={ref}: "):
                        quality.coverage_for("commit", {"QUALITY_COVERAGE_BASE": ref})
                git("merge", "--no-ff", "--no-commit", "feat/integracao")
                # O merge-base é o do commit de merge que vai nascer: as mudanças que a
                # integração traz não contam como do ticket.
                self.assertEqual(quality.coverage_for("commit", base), {
                    "estado": "medida", "base": "feat/integracao", "merge-base": tip,
                    "com": ["HEAD", "MERGE_HEAD"]})

    def _ticket(self, directory):
        """Um ticket com um commit em trama-db e trama-core no staged, sobre uma integração que
        andou em trama-llm depois do fork."""
        root, clean, git, write = self._repository(directory)
        fork = git("rev-parse", "HEAD")
        git("checkout", "-qb", "ticket")
        write("crates/trama-db/src/a.rs", "a\n")
        git("add", ".")
        git("commit", "-qm", "ticket")
        git("checkout", "-q", "feat/integracao")
        write("crates/trama-llm/src/c.rs", "c\n")
        git("add", ".")
        git("commit", "-qm", "outro ticket")
        git("checkout", "-q", "ticket")
        write("crates/trama-core/src/b.rs", "b\n")
        git("add", ".")
        return root, clean, git, fork

    def test_com_base_o_escopo_inclui_os_crates_dos_commits_anteriores_do_ticket(self):
        graph = {"trama-core": set(), "trama-db": set(), "trama-llm": set()}
        with tempfile.TemporaryDirectory() as directory:
            root, clean, git, fork = self._ticket(directory)
            with patch.object(quality, "ROOT", root), patch.dict(os.environ, clean, clear=True):
                self.assertEqual(quality.scope_for("commit", graph, {})["crates"], {
                    "trama-core": {"tocado": ["crates/trama-core/src/b.rs"]}})
                self.assertEqual(quality.scope_for("commit", graph, {}, fork)["crates"], {
                    "trama-core": {"tocado": ["crates/trama-core/src/b.rs"]},
                    "trama-db": {"tocado": ["crates/trama-db/src/a.rs"]}})
                git("commit", "-qm", "fim do ticket")
                git("merge", "--no-ff", "--no-commit", "feat/integracao")
                tip = git("rev-parse", "feat/integracao")
                self.assertEqual(quality.scope_for("commit", graph, {})["crates"], {
                    "trama-llm": {"tocado": ["crates/trama-llm/src/c.rs"]}})
                self.assertEqual(quality.scope_for("commit", graph, {}, tip)["crates"], {
                    "trama-core": {"tocado": ["crates/trama-core/src/b.rs"]},
                    "trama-db": {"tocado": ["crates/trama-db/src/a.rs"]}})

    def test_com_base_as_linhas_mudadas_incluem_os_commits_anteriores_do_ticket(self):
        with tempfile.TemporaryDirectory() as directory:
            root, clean, _, fork = self._ticket(directory)
            with patch.object(quality, "ROOT", root), patch.dict(os.environ, clean, clear=True):
                self.assertEqual(quality.changed_lines(quality.staged_diff()),
                                 {"crates/trama-core/src/b.rs": {1}})
                self.assertEqual(quality.changed_lines(quality.staged_diff(fork)),
                                 {"crates/trama-core/src/b.rs": {1},
                                  "crates/trama-db/src/a.rs": {1}})

    def _summary(self, **fields):
        with tempfile.TemporaryDirectory() as directory, \
                patch.object(quality, "ROOT", Path(directory)), \
                patch.object(quality, "CRATES", ("trama-db",)):
            out = Path(directory) / "target/quality/x"
            report = {"modo": "commit", "referência": "abc", "escopo": self._scope([]),
                      "falhas": [], "lints": [], "complexidade": [], **fields}
            quality.summary(report, out, out / "resultado.md")
            return (out / "resultado.md").read_text().splitlines()

    def test_resultado_diz_quando_a_cobertura_foi_adiada_ou_de_que_base_partiu(self):
        today = self._summary()
        self.assertEqual(self._summary(medição={"estado": "medida"}), today)
        self.assertIn("| trama-db | 0 | 0 | não medida | {'caught': None, 'missed': None, "
                      "'timeout': None, 'unviable': None, 'total_mutants': None}; saída não "
                      "executada |", today)
        deferred = self._summary(medição={"estado": "adiada"})
        self.assertIn("Cobertura adiada (`QUALITY_COVERAGE=defer`): os testes rodam sem "
                      "instrumentação. O último commit do ticket mede a cobertura com "
                      "`QUALITY_COVERAGE_BASE`.", deferred)
        self.assertTrue(any(line.startswith("| trama-db | 0 | 0 | adiada |") for line in deferred))
        based = self._summary(medição={"estado": "medida", "base": "feat/integracao",
                                       "merge-base": "abc123", "com": ["HEAD", "MERGE_HEAD"]})
        self.assertIn("Cobertura das linhas mudadas desde `feat/integracao` "
                      "(`QUALITY_COVERAGE_BASE`): merge-base `abc123`, calculado com o HEAD e o "
                      "MERGE_HEAD.", based)
        self.assertEqual(len(based), len(today) + 2)

    def test_veredito_diz_quando_a_cobertura_foi_adiada(self):
        self.assertEqual(quality.verdict({"falhas": []}), ("Portão aprovado.", 0))
        self.assertEqual(quality.verdict({"falhas": [], "medição": {"estado": "medida"}}),
                         ("Portão aprovado.", 0))
        self.assertEqual(quality.verdict({"falhas": [], "medição": {"estado": "adiada"}}),
                         ("Portão aprovado, com a cobertura adiada.", 0))
        self.assertEqual(quality.verdict({"falhas": ["clippy", "testes"],
                                          "medição": {"estado": "adiada"}}),
                         ("Portão reprovado: clippy, testes. Cobertura adiada.", 1))
        self.assertEqual(quality.verdict({"falhas": ["clippy"]}),
                         ("Portão reprovado: clippy.", 1))

    def test_relatorio_de_complexidade_vazio_reprova(self):
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaisesRegex(quality.GateError, "incompleta"):
                quality.complexity(Path(directory))

    def test_sem_linhas_nao_inventa_cem_por_cento(self):
        self.assertIsNone(quality.ratio(0, 0))
        self.assertLess(quality.ratio(89999, 100000), 90)

    def test_parser_mede_decisoes_reais_e_nao_comentarios(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "crates/trama-core/src/lib.rs"
            source.parent.mkdir(parents=True)
            source.write_text("fn complex(mut x: i32) -> i32 {\n"
                              + "if x > 0 { x -= 1; }\n" * 16 + "x\n}\n"
                              + "fn simple() { /* if while match && || ? */ }\n")
            metrics = root / "metrics"
            metrics.mkdir()
            subprocess.run(["rust-code-analysis-cli", "-m", "-O", "json", "-p", "crates",
                            "-o", str(metrics)], cwd=root, check=True, capture_output=True)
            with patch.object(quality, "ROOT", root):
                result = quality.complexity(metrics)
            self.assertEqual(len(result), 1)
            self.assertEqual(result[0]["função"], "complex")
            self.assertEqual(result[0]["ciclomática"], 17)

    def test_gate_refuses_below_10_gib_free_and_accepts_from_10_gib(self):
        gib = 1024**3
        with patch.object(quality.subprocess, "run"):
            for free in (10 * gib, 12 * gib):
                with self.subTest(free=free), patch.object(
                        quality.shutil, "disk_usage", return_value=disk(free)):
                    quality.disk_check()
            with patch.object(quality.shutil, "disk_usage", return_value=disk(10 * gib - 1)), \
                    self.assertRaisesRegex(quality.GateError, r"\b10 GiB livres"):
                quality.disk_check()

    def test_heavy_step_stops_when_free_space_drops_below_10_gib(self):
        gib = 1024**3
        readings = iter([disk(11 * gib)] * 3 + [disk(9 * gib)] * 100)
        with tempfile.TemporaryDirectory() as directory, \
                patch.object(quality, "ROOT", Path(directory)), \
                patch.object(quality.subprocess, "run"), \
                patch.object(quality.shutil, "disk_usage", side_effect=lambda _: next(readings)), \
                self.assertRaisesRegex(quality.GateError, r"\b10 GiB\b"):
            quality.run([sys.executable, "-c", "import time; time.sleep(30)"],
                        Path(directory) / "step.log", heavy=True)

    def test_below_15_gib_free_the_coverage_build_is_removed(self):
        gib = 1024**3
        for free, removed in ((15 * gib - 1, True), (15 * gib, False)):
            with self.subTest(free=free), tempfile.TemporaryDirectory() as directory, \
                    patch.object(quality, "ROOT", Path(directory)), \
                    patch.object(quality.shutil, "disk_usage", return_value=disk(free)):
                coverage = Path(directory) / "target/llvm-cov-target/debug"
                coverage.mkdir(parents=True)
                (coverage / "trama-core").write_text("binary")
                plain = Path(directory) / "target/debug"
                plain.mkdir(parents=True)
                quality.reclaim_disk()
                self.assertEqual(coverage.parent.exists(), not removed)
                self.assertTrue(plain.exists())

    def test_reclaiming_without_a_coverage_build_does_nothing(self):
        with tempfile.TemporaryDirectory() as directory, \
                patch.object(quality, "ROOT", Path(directory)), \
                patch.object(quality.shutil, "disk_usage", return_value=disk(1)):
            quality.reclaim_disk()
            self.assertEqual(list(Path(directory).iterdir()), [])


def disk(free):
    # O portão lê só o campo `free` do resultado de `shutil.disk_usage`.
    return SimpleNamespace(total=500 * 1024**3, used=500 * 1024**3 - free, free=free)


if __name__ == "__main__":
    unittest.main()
