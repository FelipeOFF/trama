"""Regressões do portão: diff, denominador e identificação de falhas."""

import json
import tempfile
import unittest
from pathlib import Path
import subprocess
from unittest.mock import patch

import quality


class QualityTests(unittest.TestCase):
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
            self.assertEqual(quality.workspace_crates(), ("trama-core", "trama-acp"))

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


if __name__ == "__main__":
    unittest.main()
