"""The autospec flow script, run against fake `autospec`, `codex` and `kimi` in a temporary
repository.

Claude runs the autospec stages; once implement passes, Codex reviews the whole diff, and Kimi
takes over when Codex is missing or out of quota.
"""

import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent
ROOT = SCRIPTS.parent

# Each fake logs its arguments and, for the reviewers, the prompt it got; FAKE_<NAME> picks
# what it does.
FAKE_AUTOSPEC = """#!/bin/sh
printf 'autospec %s\\n' "$*" >> "$FAKE_LOG"
[ "${FAKE_AUTOSPEC:-}" = fail ] && exit 4
exit 0
"""

FAKE_CODEX = """#!/bin/sh
printf 'codex %s\\n' "$*" >> "$FAKE_LOG"
cat > "$FAKE_DIR/codex-prompt.md"
report=$(sed -n 's/^Escreva `\\(.*\\)` em PT-BR.*/\\1/p' "$FAKE_DIR/codex-prompt.md")
case "${FAKE_CODEX:-ok}" in
    ok) printf 'APPROVED\\n' > "$report" ;;
    quota) echo "ERROR: You've hit your usage limit." ; exit 1 ;;
    crash) echo "ERROR: something else broke" ; exit 1 ;;
esac
"""

FAKE_KIMI = """#!/bin/sh
printf 'kimi %s\\n' "$1 $2" >> "$FAKE_LOG"
if [ "$1" = -m ]; then
    printf '%s' "$4" > "$FAKE_DIR/kimi-prompt.md"
fi
report=$(sed -n 's/^Escreva `\\(.*\\)` em PT-BR.*/\\1/p' "$FAKE_DIR/kimi-prompt.md")
case "${FAKE_KIMI:-ok}" in
    ok) printf 'APPROVED\\nTo resume this session: kimi -S 1234\\nfim\\n' > "$report" ;;
    continue) [ "$1" = -c ] && printf 'APPROVED\\n' > "$report" ;;
    quota) echo "Error 429: quota exceeded" ;;
esac
echo "To resume this session: kimi -S 1234"
"""


class AutospecCycleTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        base = Path(self.directory.name).resolve()
        self.base = base
        self.root = base / "repo"
        (self.root / "scripts").mkdir(parents=True)
        (self.root / ".autospec" / "review").mkdir(parents=True)
        shutil.copy(SCRIPTS / "autospec_cycle.sh", self.root / "scripts")
        shutil.copy(ROOT / ".autospec" / "review" / "reviewer-prompt.md",
                    self.root / ".autospec" / "review")
        (self.root / ".gitignore").write_text(".autospec/tmp/\n")
        (self.root / "specs" / "001-login").mkdir(parents=True)
        (self.root / "specs" / "001-login" / "tasks.yaml").write_text("tasks: []\n")
        self.bin = base / "bin"
        self.bin.mkdir()
        for name, body in (("autospec", FAKE_AUTOSPEC), ("codex", FAKE_CODEX),
                           ("kimi", FAKE_KIMI)):
            self.fake(name, body)
        self.log = base / "calls.log"
        self.env = {
            "PATH": f"{self.bin}:/usr/bin:/bin",
            "HOME": str(base),
            "FAKE_LOG": str(self.log),
            "FAKE_DIR": str(base),
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_CONFIG_NOSYSTEM": "1",
        }
        self.git("init", "-q", "-b", "main")
        self.git("add", ".")
        self.git("commit", "-q", "-m", "first")
        self.git("checkout", "-q", "-b", "spec/001-login")

    def tearDown(self):
        self.directory.cleanup()

    def fake(self, name, body):
        path = self.bin / name
        path.write_text(body)
        path.chmod(0o755)

    def git(self, *args):
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.com",
                        "-c", "commit.gpgsign=false", *args],
                       cwd=self.root, env=self.env, check=True, capture_output=True)

    def run_cycle(self, *args, **env):
        return subprocess.run(["bash", "scripts/autospec_cycle.sh", *args], cwd=self.root,
                              env={**self.env, **env}, capture_output=True, text=True)

    def calls(self):
        return self.log.read_text().splitlines() if self.log.exists() else []

    def report(self):
        return (self.root / "specs" / "001-login" / "review.md").read_text()

    def test_codex_revisa_com_o_prompt_da_spec_e_da_base(self):
        result = self.run_cycle("review", "--base", "main")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual([c.split()[0] for c in self.calls()], ["codex"])
        self.assertIn("-m gpt-6.2-sol -s danger-full-access -c approval_policy=never",
                      self.calls()[0])
        prompt = (self.base / "codex-prompt.md").read_text()
        self.assertNotIn("{{", prompt)
        self.assertIn("`git diff main...HEAD`", prompt)
        self.assertIn("`specs/001-login/spec.yaml`", prompt)
        self.assertIn("Co-Authored-By: Codex <noreply@openai.com>", prompt)
        self.assertIn("QUALITY_COVERAGE_BASE=main", prompt)
        self.assertIn("Revisado por: codex", result.stdout)
        self.assertEqual(self.report(), "APPROVED\n")

    def test_kimi_assume_quando_o_codex_esta_sem_cota(self):
        result = self.run_cycle("review", FAKE_CODEX="quota")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual([c.split()[0] for c in self.calls()], ["codex", "kimi"])
        self.assertIn("kimi -m kimi-code/kimi-for-coding", self.calls()[1])
        prompt = (self.base / "kimi-prompt.md").read_text()
        self.assertIn("Co-Authored-By: Kimi K2.8 <noreply@moonshot.ai>", prompt)
        self.assertIn("Revisado por: kimi", result.stdout)

    def test_kimi_assume_quando_o_codex_nao_esta_instalado(self):
        (self.bin / "codex").unlink()
        result = self.run_cycle("review")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual([c.split()[0] for c in self.calls()], ["kimi"])

    def test_outra_falha_do_codex_para_sem_chamar_o_kimi(self):
        result = self.run_cycle("review", FAKE_CODEX="crash")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual([c.split()[0] for c in self.calls()], ["codex"])

    def test_o_kimi_continua_a_sessao_ate_escrever_o_relatorio(self):
        result = self.run_cycle("review", AUTOSPEC_REVIEWER="kimi", FAKE_KIMI="continue")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.calls(), ["kimi -m kimi-code/kimi-for-coding", "kimi -c -p"])

    def test_sem_nenhum_reviewer_o_script_falha(self):
        result = self.run_cycle("review", FAKE_CODEX="quota", FAKE_KIMI="quota")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("nenhum reviewer disponível", result.stderr)

    def test_o_relatorio_nao_guarda_id_de_sessao(self):
        result = self.run_cycle("review", AUTOSPEC_REVIEWER="kimi")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.report(), "APPROVED\nfim\n")

    def test_implement_que_falha_nao_chama_o_review(self):
        result = self.run_cycle("implement", FAKE_AUTOSPEC="fail")
        self.assertEqual(result.returncode, 4)
        self.assertEqual(self.calls(), ["autospec implement"])

    def test_implement_que_passa_chama_o_review_da_spec_pedida(self):
        self.git("checkout", "-q", "main")
        result = self.run_cycle("implement", "001", "--base=main")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual([c.split()[0] for c in self.calls()], ["autospec", "codex"])
        self.assertEqual(self.calls()[0], "autospec implement 001")
        self.assertEqual(self.report(), "APPROVED\n")

    def test_all_roda_os_estagios_e_o_review(self):
        result = self.run_cycle("all", "Adiciona login")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.calls()[0], "autospec all Adiciona login")
        self.assertEqual(self.calls()[1].split()[0], "codex")

    def test_base_inexistente_e_modo_invalido_falham_antes_de_rodar(self):
        self.assertNotEqual(self.run_cycle("review", "--base", "nada").returncode, 0)
        self.assertEqual(self.run_cycle("outro").returncode, 2)
        self.assertEqual(self.calls(), [])


if __name__ == "__main__":
    unittest.main()
