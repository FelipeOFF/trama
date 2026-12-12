#!/usr/bin/env python3
"""Portão local de qualidade; relatórios completos ficam em target/quality/."""

import argparse
import collections
import json
import os
from pathlib import Path
import posixpath
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
PRIORITY_CRATES = ("trama-core", "trama-sync", "trama-db", "trama-llm")
CRATES = PRIORITY_CRATES
MIN_COVERAGE = 90
MAX_CYCLOMATIC = 15
GIB = 1024**3
MIN_FREE = 10 * GIB
# Below this, the coverage build is removed before the heavy steps.
RECLAIM_BELOW = 15 * GIB
# Configurações que o Cargo, o rustc, o clippy e o rustfmt leem sozinhos: valem para todos os crates.
WORKSPACE_FILES = {"Cargo.toml", "Cargo.lock", "rust-toolchain", "rust-toolchain.toml",
                   "clippy.toml", ".clippy.toml", "rustfmt.toml", ".rustfmt.toml"}
WORKSPACE_DIRS = (".cargo/",)
GATE_DIRS = ("scripts/", ".githooks/")
DOCUMENTATION_DIRS = ("docs/",)
AGENT_DIRS = (".autospec/", ".claude/", ".agents/")
SCOPE_REASONS = ("tocado", "arquivo embutido", "dependente de")
# Comentários, strings (comuns, de bytes e cruas) e chars do Rust, nesta ordem de preferência.
RUST_TOKEN = re.compile(r"""
    //[^\n]*
  | /\*.*?\*/
  | b?r(?P<hashes>\#*)"(?P<raw>.*?)"(?P=hashes)
  | b?"(?P<text>(?:[^"\\]|\\.)*)"
  | b?'(?:[^'\\\n]|\\u\{[0-9a-fA-F]+\}|\\.)'
""", re.S | re.X)
# A string seguinte é um caminho relativo ao arquivo-fonte.
EMBED_CONTEXT = re.compile(r"(?:\binclude(?:_str|_bytes)?!\s*\(|#\s*\[\s*path\s*=)\s*$")
MANIFEST_JOIN = re.compile(r"^\s*\)\s*\)?\s*\.join\(\s*$")
MANIFEST_CONCAT = re.compile(r"^\s*\)\s*,\s*$")


class GateError(Exception):
    pass


def say(message):
    print(message, flush=True)


def command_env(command, env=None):
    # Git must retain the hook's temporary index for partial commits and commit -a.
    if command[0] == "git":
        return env
    local = subprocess.check_output(
        ["git", "rev-parse", "--local-env-vars"], cwd=ROOT, text=True).splitlines()
    inherited = os.environ if env is None else env
    return {key: value for key, value in inherited.items() if key not in local}


def capture(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True, env=command_env(args)).strip()


def workspace_metadata():
    return json.loads(capture("cargo", "metadata", "--no-deps", "--format-version=1", "--locked"))


def workspace_graph(metadata):
    """Cada crate do workspace com os crates do workspace de que depende (normal, build ou dev)."""
    members = set(metadata["workspace_members"])
    packages = [package for package in metadata["packages"] if package["id"] in members]
    directories = {}
    for package in packages:
        name = package["name"]
        directory = Path(package["manifest_path"]).resolve().parent
        if directory != ROOT / "crates" / name:
            raise GateError(f"Crate {name}: o portão espera o código em crates/{name}.")
        directories[directory] = name
    if not directories:
        raise GateError("O workspace não contém crates para validar.")
    graph = {}
    for package in packages:
        paths = (Path(dependency["path"]).resolve()
                 for dependency in package.get("dependencies", []) if dependency.get("path"))
        graph[package["name"]] = {directories[path] for path in paths
                                  if path in directories} - {package["name"]}
    return graph


def workspace_binaries(metadata):
    """Cada binário dos crates do workspace com o crate dono, e o primeiro teste de integração de
    cada crate: compilar um teste de integração compila também os binários do crate."""
    members = set(metadata["workspace_members"])
    binaries, tests = {}, {}
    for package in metadata["packages"]:
        if package["id"] not in members:
            continue
        for target in package.get("targets", []):
            if "bin" in target["kind"]:
                binaries[target["name"]] = package["name"]
            elif "test" in target["kind"]:
                tests[package["name"]] = min(tests.get(package["name"], target["name"]),
                                             target["name"])
    return binaries, tests


def test_source(path):
    parts = Path(path).parts
    return "tests" in parts[2:] or Path(path).stem.endswith("_tests")


def helper_binaries(targets, binaries, sources):
    """Os binários de crates fora do escopo que os testes do escopo sobem, por crate dono.

    Os testes acham esses binários pelo nome, ao lado do próprio executável, e o `cargo test -p`
    só compila os binários dos crates escolhidos."""
    if targets is None:
        return {}
    needed = collections.defaultdict(set)
    for crate, _, path, text in sources:
        if not test_source(path):
            continue
        for _, value in rust_strings(text):
            owner = binaries.get(value)
            if owner and owner != crate and owner not in targets:
                needed[owner].add(value)
    return {owner: sorted(names) for owner, names in sorted(needed.items())}


PATH_MODULE = re.compile(r'#\[path\s*=\s*"([^"]+)"\]')


def included_modules(sources, root=None):
    """Os arquivos de teste dados e os que eles trazem de outro lugar por `#[path]`.

    Um teste do escopo pode incluir os fakes de outro crate, e os binários que esses fakes sobem
    contam como do crate que os inclui."""
    root = Path(root or ROOT)
    seen, pending = set(), list(sources)
    while pending:
        crate, crate_dir, path, text = pending.pop(0)
        if path in seen:
            continue
        seen.add(path)
        yield crate, crate_dir, path, text
        if not test_source(path):
            continue
        for match in PATH_MODULE.finditer(text):
            target = (root / Path(path).parent / match.group(1)).resolve()
            try:
                relative = target.relative_to(root.resolve()).as_posix()
                included = target.read_text(errors="replace")
            except (ValueError, OSError):
                continue
            pending.append((crate, crate_dir, relative, included))


def ordered(names):
    names = set(names)
    return (tuple(name for name in PRIORITY_CRATES if name in names)
            + tuple(sorted(names - set(PRIORITY_CRATES))))


def dependents(graph, crates):
    """Os crates dados e os que dependem deles, direta ou transitivamente."""
    users = collections.defaultdict(set)
    for crate, dependencies in graph.items():
        for dependency in dependencies:
            users[dependency].add(crate)
    found, pending = set(crates), list(crates)
    while pending:
        for user in users[pending.pop()] - found:
            found.add(user)
            pending.append(user)
    return found


def rust_strings(text):
    """As strings de um arquivo Rust, fora de comentários, com o código entre cada uma e a anterior."""
    result = []
    end = 0
    for match in RUST_TOKEN.finditer(text):
        value = match["raw"] if match["raw"] is not None else match["text"]
        if value is not None:
            result.append((text[end:match.start()], value))
        end = match.end()
    return result


def resolve(base, value):
    """O caminho relativo à raiz do repositório, ou None se ele sai do repositório ou é a raiz."""
    if not value or value.startswith("/") or "\n" in value:
        return None
    path = posixpath.normpath(posixpath.join(base, value))
    if path in (".", "..") or path.startswith("../"):
        return None
    return path


def source_links(crate_dir, path, text):
    """Arquivos e diretórios fora do crate que este arquivo-fonte embute ou lê."""
    strings = rust_strings(text)
    found = set()
    anchors = []
    for index, (before, value) in enumerate(strings):
        if EMBED_CONTEXT.search(before):
            found.add(resolve(posixpath.dirname(path), value))
            continue
        # O Cargo roda testes e build scripts no diretório do crate: "../" sai dele.
        if value.startswith("../"):
            found.add(resolve(crate_dir, value))
        if value != "CARGO_MANIFEST_DIR" or index + 1 == len(strings):
            continue
        between, following = strings[index + 1]
        anchor = posixpath.normpath(posixpath.join(crate_dir, following))
        if MANIFEST_JOIN.match(between) and not (anchor == ".." or anchor.startswith("../")):
            anchors.append(anchor)
        elif MANIFEST_CONCAT.match(between):
            found.add(resolve(crate_dir, following.lstrip("/")))
    if any(value == "CARGO_MANIFEST_DIR" for _, value in strings):
        # Num arquivo que monta caminhos a partir do manifest, qualquer string pode ser um deles.
        for anchor in [crate_dir, *anchors]:
            found.update(resolve(anchor, value) for _, value in strings
                         if value != "CARGO_MANIFEST_DIR")
    return {link for link in found if link and link != crate_dir
            and not link.startswith(crate_dir + "/") and not crate_dir.startswith(link + "/")}


def embedded_links(sources):
    """Para cada arquivo ou diretório fora de um crate, os crates que o embutem ou leem."""
    links = collections.defaultdict(set)
    for crate, crate_dir, path, text in sources:
        for link in source_links(crate_dir, path, text):
            links[link].add(crate)
    return dict(links)


def crate_sources(crates):
    for crate in crates:
        for file in sorted((ROOT / "crates" / crate).rglob("*.rs")):
            yield (crate, f"crates/{crate}", file.relative_to(ROOT).as_posix(),
                   file.read_text(errors="replace"))


def staged_files(base=None):
    """Os arquivos do staged; com `base`, também os que mudaram desde esse commit.

    Sem `base`, no commit de um merge, o índice é comparado ao HEAD, o primeiro pai."""
    output = capture("git", "-c", "core.quotePath=false", "diff", "--cached", "--name-only",
                     "--no-renames", "-z", *([base] if base else []))
    return [path for path in output.split("\0") if path]


def staged_diff(base=None):
    """O diff do staged, sem contexto; com `base`, desde esse commit."""
    command = ["git", "-c", "core.quotePath=false", "diff", "--cached", "--no-ext-diff",
               "--no-renames", "--unified=0", *([base] if base else [])]
    return subprocess.check_output(command, cwd=ROOT, text=True, env=command_env(command))


def classify(path, graph, links):
    """O motivo de um arquivo do staged e os crates que ele toca ou que o embutem."""
    users = {crate for link, crates in links.items()
             if path == link or path.startswith(link + "/") for crate in crates}
    parts = path.split("/")
    if parts[0] == "crates":
        if len(parts) > 2 and parts[1] in graph:
            return "tocado", {parts[1]}, users
        return "workspace", set(), set()
    if path in WORKSPACE_FILES or path.startswith(WORKSPACE_DIRS):
        return "workspace", set(), set()
    if users:
        return "arquivo embutido", set(), users
    if path.startswith(GATE_DIRS):
        return "portão", set(), set()
    if path.startswith(AGENT_DIRS):
        return "agente", set(), set()
    if path.startswith(DOCUMENTATION_DIRS) or path.endswith(".md"):
        return "documentação", set(), set()
    return "workspace", set(), set()


def validation_scope(staged, graph, links, force=None):
    """Os crates que o commit valida e por quê; qualquer item em "workspace" valida todos."""
    scope = {"workspace": [force] if force else [], "documentação": [], "portão": [], "agente": [],
             "crates": {}}
    reasons = collections.defaultdict(lambda: collections.defaultdict(list))
    for path in staged:
        kind, touched, users = classify(path, graph, links)
        if kind in scope:
            scope[kind].append(path)
        for crate in touched:
            reasons[crate]["tocado"].append(path)
        for crate in users:
            reasons[crate]["arquivo embutido"].append(path)
    affected = dependents(graph, set(reasons))
    for crate in ordered(affected):
        through = graph[crate] & affected
        if through:
            reasons[crate]["dependente de"] = list(ordered(through))
        scope["crates"][crate] = {kind: reasons[crate][kind]
                                  for kind in SCOPE_REASONS if reasons[crate][kind]}
    return scope


def scope_for(mode, graph, environ=os.environ, base=None):
    choice = environ.get("QUALITY_SCOPE", "")
    if choice not in ("", "workspace"):
        raise GateError(f"QUALITY_SCOPE={choice}: o único valor aceito é workspace.")
    if mode == "full":
        return validation_scope([], graph, {}, "modo full")
    if choice:
        return validation_scope([], graph, {}, "QUALITY_SCOPE=workspace")
    return validation_scope(staged_files(base), graph, embedded_links(crate_sources(graph)))


def merging():
    """Se o commit em preparo é um merge."""
    command = ["git", "rev-parse", "-q", "--verify", "MERGE_HEAD"]
    return subprocess.run(command, cwd=ROOT, env=command_env(command),
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0


def merge_base(ref):
    """O merge-base da ref com o commit em preparo e as pontas que entraram no cálculo.

    Num merge, o commit que vai nascer tem o HEAD e o MERGE_HEAD como pais. O `git merge-base
    A B C` calcula a base de A com esse merge hipotético, e o que a integração traz no merge
    não conta como mudança do ticket."""
    try:
        commit = capture("git", "rev-parse", "-q", "--verify", "--end-of-options",
                         f"{ref}^{{commit}}")
    except subprocess.CalledProcessError:
        raise GateError(f"QUALITY_COVERAGE_BASE={ref}: a ref não resolve para um "
                        "commit.") from None
    tips = ["HEAD", "MERGE_HEAD"] if merging() else ["HEAD"]
    try:
        return capture("git", "merge-base", commit, *tips), tips
    except subprocess.CalledProcessError:
        raise GateError(f"QUALITY_COVERAGE_BASE={ref}: a ref não tem merge-base com o "
                        "HEAD.") from None


def coverage_for(mode, environ=os.environ):
    """Como o commit mede a cobertura: sobre o staged, desde o merge-base de uma ref ou adiada
    para o fim do ticket."""
    choice = environ.get("QUALITY_COVERAGE", "")
    base = environ.get("QUALITY_COVERAGE_BASE", "")
    if choice not in ("", "defer"):
        raise GateError(f"QUALITY_COVERAGE={choice}: o único valor aceito é defer.")
    if mode == "full":
        if choice or base:
            raise GateError("QUALITY_COVERAGE e QUALITY_COVERAGE_BASE só valem no modo commit; "
                            "o full mede sempre a cobertura do workspace.")
        return {"estado": "medida"}
    if choice:
        if merging():
            raise GateError(
                "QUALITY_COVERAGE=defer num commit de merge: o merge da ponta da integração é o "
                "ponto de medir a cobertura de tudo o que o ticket mudou. Rode sem o defer e com "
                "QUALITY_COVERAGE_BASE=feat/<integração>.")
        if base:
            raise GateError("QUALITY_COVERAGE_BASE vale só numa execução com cobertura; "
                            "tire o QUALITY_COVERAGE=defer.")
        return {"estado": "adiada"}
    if not base:
        return {"estado": "medida"}
    commit, tips = merge_base(base)
    return {"estado": "medida", "base": base, "merge-base": commit, "com": tips}


def scope_targets(scope):
    """None valida o workspace inteiro; uma tupla vazia, nenhum crate."""
    return None if scope["workspace"] else ordered(scope["crates"])


def listing(items, limit=5):
    shown = ", ".join(items[:limit])
    return shown + (f" e mais {len(items) - limit}" if len(items) > limit else "")


def scope_lines(scope):
    if scope["workspace"]:
        return [f"Escopo: workspace inteiro ({listing(scope['workspace'])})."]
    crates = ordered(scope["crates"])
    if not crates:
        lines = ["Escopo: nenhum crate afetado; clippy e llvm-cov ficam de fora."]
    else:
        lines = [f"Escopo: {len(crates)} crate{'s' if len(crates) > 1 else ''}."]
    for crate in crates:
        lines.append(f"  {crate}: " + "; ".join(
            f"{kind} {listing(items)}" for kind, items in scope["crates"][crate].items()))
    if scope["documentação"]:
        lines.append(f"  Só documentação: {listing(scope['documentação'])}")
    if scope["portão"]:
        lines.append(f"  Portão (testes Python): {listing(scope['portão'])}")
    if scope["agente"]:
        lines.append(f"  Só configuração de agente: {listing(scope['agente'])}")
    return lines


def coverage_lines(coverage):
    """Como a cobertura foi medida, quando não é a do staged de hoje."""
    if coverage.get("estado") == "adiada":
        return ["Cobertura adiada (`QUALITY_COVERAGE=defer`): os testes rodam sem "
                "instrumentação. O último commit do ticket mede a cobertura com "
                "`QUALITY_COVERAGE_BASE`."]
    if coverage.get("base"):
        return [f"Cobertura das linhas mudadas desde `{coverage['base']}` "
                f"(`QUALITY_COVERAGE_BASE`): merge-base `{coverage['merge-base']}`, calculado "
                f"com o {' e o '.join(coverage['com'])}."]
    return []


def package_args(targets):
    if targets is None:
        return ["--workspace"]
    return [argument for crate in targets for argument in ("-p", crate)]


def disk_check():
    command = ["df", "-h", str(Path.home())]
    subprocess.run(command, check=True, env=command_env(command))
    for path in (ROOT, Path.home(), Path(tempfile.gettempdir())):
        if shutil.disk_usage(path).free < MIN_FREE:
            raise GateError(f"Disco em {path}: libere espaço até ter {MIN_FREE // GIB} GiB livres.")


def reclaim_disk():
    """Removes the worktree's coverage build when free space is below RECLAIM_BELOW."""
    coverage = ROOT / "target/llvm-cov-target"
    if coverage.exists() and shutil.disk_usage(ROOT).free < RECLAIM_BELOW:
        shutil.rmtree(coverage)
        say(f"Less than {RECLAIM_BELOW // GIB} GiB free: removed target/llvm-cov-target.")


def run(command, log, *, timeout=None, env=None, heavy=False):
    if heavy:
        disk_check()
    say(f"Executando {command[0]} {' '.join(command[1:4])}; saída: {log.relative_to(ROOT)}")
    started = time.monotonic()
    with log.open("w") as output:
        process = subprocess.Popen(command, cwd=ROOT, stdout=output,
                                   stderr=subprocess.STDOUT, env=command_env(command, env),
                                   start_new_session=True)
        try:
            while process.poll() is None:
                if heavy and shutil.disk_usage(ROOT).free < MIN_FREE:
                    raise GateError(f"Disco abaixo de {MIN_FREE // GIB} GiB; etapa interrompida.")
                if timeout is not None and time.monotonic() - started >= timeout:
                    raise TimeoutError
                time.sleep(1)
        except (TimeoutError, GateError, KeyboardInterrupt):
            os.killpg(process.pid, signal.SIGTERM)
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait()
            if sys.exc_info()[0] is TimeoutError:
                return 124
            raise
    return process.returncode


def production(path):
    parts = Path(path).parts
    return (len(parts) >= 4 and parts[0] == "crates" and parts[2] == "src"
            and path.endswith(".rs") and not Path(path).stem.endswith("_tests"))


def changed_lines(diff):
    result = collections.defaultdict(set)
    path = None
    for line in diff.splitlines():
        if line.startswith("+++ b/"):
            path = line[6:]
        elif line.startswith("+++ "):
            path = None
        elif path and line.startswith("@@ "):
            match = re.search(r"\+(\d+)(?:,(\d+))? @@", line)
            if match:
                start, count = int(match[1]), int(match[2] or 1)
                result[path].update(range(start, start + count))
    return result


def lcov_lines(text):
    result = collections.defaultdict(dict)
    path = None
    for line in text.splitlines():
        if line.startswith("SF:"):
            source = Path(line[3:])
            try:
                path = str(source.relative_to(ROOT)) if source.is_absolute() else str(source)
            except ValueError:
                path = None
            if path and not production(path):
                path = None
        elif path and line.startswith("DA:"):
            number, count, *_ = line[3:].split(",")
            result[path][int(number)] = max(result[path].get(int(number), 0), int(count))
    return result


def ratio(covered, total):
    return 100.0 * covered / total if total else None


def coverage_stats(lines, changed=None, crates=None):
    """Linhas cobertas e executáveis por crate; com `crates`, só as desses crates entram."""
    stats = {crate: [0, 0] for crate in (CRATES if crates is None else crates)}
    missing = []
    for path, counts in lines.items():
        if crates is not None and Path(path).parts[1] not in crates:
            continue
        for number, count in counts.items():
            if changed is not None and number not in changed.get(path, set()):
                continue
            crate = stats.setdefault(Path(path).parts[1], [0, 0])
            crate[1] += 1
            crate[0] += bool(count)
            if not count:
                missing.append(f"{path}:{number}")
    return stats, missing


def diagnostics(log):
    unique = {}
    for line in log.read_text().splitlines():
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if event.get("reason") != "compiler-message":
            continue
        msg = event["message"]
        if msg["level"] not in ("warning", "error"):
            continue
        for span in msg["spans"]:
            path = span["file_name"]
            if span["is_primary"] and path.startswith("crates/"):
                key = (path, span["line_start"], (msg.get("code") or {}).get("code"), msg["message"])
                unique[key] = {"arquivo": path, "linha": span["line_start"],
                               "lint": key[2], "mensagem": msg["message"]}
    return list(unique.values())


def complexity(directory):
    violations = []
    checked = set()

    def visit(space, path):
        if space["kind"] in ("function", "closure"):
            # sum inclui filhos; subtraí-los dá a ciclomática desta função apenas.
            own = space["metrics"]["cyclomatic"]["sum"] - sum(
                child["metrics"]["cyclomatic"]["sum"] for child in space["spaces"])
            if own > MAX_CYCLOMATIC:
                violations.append({"arquivo": path, "linha": space["start_line"],
                                   "função": space["name"], "ciclomática": own})
        for child in space["spaces"]:
            visit(child, path)

    for file in directory.rglob("*.json"):
        data = json.loads(file.read_text())
        path = data["name"]
        if production(path):
            checked.add(path)
            visit(data, path)
    expected = {str(p.relative_to(ROOT)) for p in (ROOT / "crates").glob("*/src/**/*.rs")
                if production(str(p.relative_to(ROOT)))}
    if expected != checked:
        raise GateError(f"Complexidade incompleta: {sorted(expected - checked)}")
    return violations


def mutation_command(source, crate, destination, diff, *, everything):
    """O cargo-mutants de um crate. Cada mutante roda os testes do workspace pelo nextest, com
    um processo por teste, como o portão; sem `everything`, só nas linhas do diff."""
    command = ["cargo", "mutants", "--dir", str(source), "-p", crate, "--test-workspace", "true",
               "--test-tool", "nextest", "--baseline", "skip", "--timeout", "120",
               "--build-timeout", "600", "--jobs", "2", "--output", str(destination),
               "--colors", "never", "--exclude", "**/*_tests.rs"]
    return command if everything else [*command, "--in-diff", str(diff)]


def mutations(args, out, diff):
    results = {}
    # Congela código e testes antes das cópias por crate, sem tocar no índice/worktree.
    source = out / "fonte"
    source.mkdir()
    paths = subprocess.check_output(["git", "ls-files", "--cached", "--others", "--exclude-standard", "-z"], cwd=ROOT)
    for raw in paths.split(b"\0"):
        if not raw:
            continue
        relative = Path(os.fsdecode(raw))
        original = ROOT / relative
        if original.is_file():
            destination = source / relative
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(original, destination)
    say(f"Base dos mutantes congelada em {source.relative_to(ROOT)}.")
    for crate in CRATES:
        destination = out / crate
        destination.mkdir()
        command = mutation_command(source, crate, destination, diff, everything=args.all)
        with tempfile.TemporaryDirectory(prefix="mutants-", dir=out) as scratch:
            env = os.environ | {"TMPDIR": scratch}
            code = run(command, destination / "execução.log", timeout=args.mutation_budget,
                       heavy=True, env=env)
        result_file = destination / "mutants.out/outcomes.json"
        result = json.loads(result_file.read_text()) if result_file.exists() else {}
        results[crate] = {"saída": code, "resultado": result}
        say(f"Mutação em {crate}: código {code}; detalhes em {destination.relative_to(ROOT)}")
    return results


def nightly_check(out):
    installed = capture("rustup", "toolchain", "list").splitlines()
    nightly = next((line.split()[0] for line in installed if line.startswith("nightly")), None)
    if nightly is None:
        say("Concorrência dinâmica não executada: nightly não instalado.")
        return {"estado": "não executado: nightly não instalado"}
    # Miri cobre o núcleo sem FFI; banco, rede e keychain exigem TSan/outro ambiente.
    component = run(["rustup", "component", "add", "miri", "--toolchain", nightly],
                    out / "miri-instalação.log", heavy=True)
    if component:
        return {"estado": "falha ao preparar Miri", "saída": component}
    code = run(["cargo", f"+{nightly}", "miri", "test", "-p", "trama-core", "--lib"],
               out / "miri.log", heavy=True)
    return {"estado": "Miri em trama-core; FFI/rede fora do escopo", "saída": code}


INSTRUMENTED = ("cargo", "llvm-cov", "--no-report")
PLAIN = ("cargo", "test")
# Um processo por teste (#101): um teste não vaza estado para outro no binário único do crate. O
# `--no-fail-fast` lista todas as falhas numa execução, e um escopo sem testes passa, como no
# `cargo test`.
NEXTEST_FLAGS = ("--locked", "--no-fail-fast", "--no-tests=warn")


def helper_builds(out, report, helpers, integration_tests, build=INSTRUMENTED):
    """Compila no build dos testes (`build`: o instrumentado ou o comum) os binários de fora do
    escopo que os testes sobem, pelo primeiro teste de integração do crate dono, só listado:
    nenhum teste desse crate roda. O `--no-report` não aceita `--no-clean`; o `cargo llvm-cov`
    do escopo limpa só os crates dele, e os binários ficam."""
    for owner, names in helpers.items():
        say(f"Binários de teste de {owner} para o escopo: {', '.join(names)}.")
        code = run([*build, "-p", owner,
                    "--test", integration_tests[owner], "--locked", "--", "--list"],
                   out / f"binarios-{owner}.log", heavy=True)
        if code:
            report["falhas"].append(f"binários de teste de {owner}")
            return code
    return 0


# O resumo do nextest: "Summary [ 1.2s] 12 tests run: 10 passed (1 slow), 2 failed, 3 skipped".
NEXTEST_SUMMARY = re.compile(r"^\s*Summary \[.*?\] \d+ tests? run: (?P<counts>.*)$", re.M)


def suite_results(log, code):
    """Aprovados e ignorados no resumo do nextest; o nextest conta os ignorados como skipped."""
    counts = {"passed": 0, "skipped": 0}
    for summary in NEXTEST_SUMMARY.finditer(log.read_text()):
        for number, kind in re.findall(r"(\d+) (passed|skipped)", summary["counts"]):
            counts[kind] += int(number)
    return {"aprovados": counts["passed"], "ignorados": counts["skipped"], "saída": code}


def plain_tests(out, report, targets, helpers=None, integration_tests=None):
    """Os testes do escopo sem instrumentação, com a cobertura adiada para o fim do ticket, pelo
    `cargo nextest run`, que não roda doctests, como o `cargo llvm-cov nextest`."""
    if helpers and helper_builds(out, report, helpers, integration_tests, PLAIN):
        report["testes"] = "não executados: os binários de teste de outro crate não compilaram"
        return 1
    tests = run(["cargo", "nextest", "run", *package_args(targets), *NEXTEST_FLAGS],
                out / "testes.log", heavy=True)
    report["testes"] = suite_results(out / "testes.log", tests)
    if tests:
        report["falhas"].append("testes")
    return tests


def coverage_check(out, diff, report, targets, helpers=None, integration_tests=None,
                   base=None):
    """Testes instrumentados pelo llvm-cov e cobertura mínima nos crates do escopo e nas linhas
    do diff, que vai desde o merge-base de `base` quando há uma."""
    crates = CRATES if targets is None else targets
    if helpers and helper_builds(out, report, helpers, integration_tests):
        report["testes"] = "não executados: os binários de teste de outro crate não compilaram"
        return 1
    tests = run(["cargo", "llvm-cov", "nextest", *package_args(targets), *NEXTEST_FLAGS,
                 "--lcov", "--output-path", str(out / "coverage.lcov")], out / "testes.log",
                heavy=True)
    report["testes"] = suite_results(out / "testes.log", tests)
    if tests:
        report["falhas"].append("testes/cobertura")
    if (out / "coverage.lcov").exists():
        lines = lcov_lines((out / "coverage.lcov").read_text())
        if not lines or any(not any(f"/{crate}/" in path for path in lines) for crate in crates):
            raise GateError("Relatório de cobertura vazio ou sem algum crate.")
        stats, missing = coverage_stats(lines, crates=crates)
        changed, diff_missing = coverage_stats(lines, changed_lines(diff.read_text()), crates)
        report["cobertura"], report["cobertura_diff"] = stats, changed
        (out / "linhas-sem-cobertura.txt").write_text("\n".join(missing))
        (out / "diff-sem-cobertura.txt").write_text("\n".join(diff_missing))
        scope = "workspace" if targets is None else "dos crates afetados"
        lines_name = f"desde {base}" if base else "staged"
        for name, values in ((scope, stats), (lines_name, changed)):
            hit, total = map(sum, zip(*values.values()))
            say(f"Cobertura {name}: {hit}/{total}" + (f" ({ratio(hit, total):.2f}%)." if total else " (sem linhas executáveis)."))
            if (total and hit * 100 < total * MIN_COVERAGE) or (name == scope and not total):
                report["falhas"].append(f"cobertura {name} < 90%")
    return tests


def crate_checks(mode, out, diff, report, targets, helpers=None, integration_tests=None,
                 coverage=None):
    """Clippy e testes nos crates do escopo; devolve a saída dos testes, ou None sem crate.
    `helpers` são os binários de outros crates que os testes do escopo sobem;
    `integration_tests`, o teste de integração que os compila em cada crate dono; e `coverage`,
    a medição que `coverage_for` escolheu (sem ela, a cobertura do staged)."""
    coverage = coverage or {"estado": "medida"}
    if targets == ():
        say("Clippy e llvm-cov pulados: nenhum crate afetado.")
        report["testes"] = "não executados: nenhum crate afetado"
        return None
    command = ["cargo", "clippy", *package_args(targets), "--all-targets", "--locked",
               "--message-format=json", "--", "-D", "warnings"]
    if mode == "full":
        command += ["--cap-lints", "warn"]
    clippy = run(command, out / "clippy.jsonl", heavy=True)
    report["lints"] = diagnostics(out / "clippy.jsonl")
    if clippy or report["lints"]:
        report["falhas"].append("clippy")
    if coverage["estado"] == "adiada":
        return plain_tests(out, report, targets, helpers, integration_tests)
    return coverage_check(out, diff, report, targets, helpers, integration_tests,
                          coverage.get("base"))


def summary(report, out, path):
    rows = ["# Primeiro resultado do portão de qualidade", "",
            f"Commit de referência: `{report['referência']}`.",
            f"Modo: `{report['modo']}`. Relatórios: `{out.relative_to(ROOT)}`.", ""]
    first, *details = scope_lines(report["escopo"])
    coverage = report.get("medição", {})
    measured = coverage_lines(coverage)
    deferred = coverage.get("estado") == "adiada"
    rows += [first, "", *(f"- {line.strip()}" for line in details), *([""] if details else []),
             *measured, *([""] if measured else []),
             "| Crate | Lints | Funções > 15 | Linhas cobertas | Mutação |",
             "|---|---:|---:|---:|---|"]
    for crate in CRATES:
        lint = sum(f"/{crate}/" in d["arquivo"] for d in report["lints"])
        complexity_count = sum(f"/{crate}/" in d["arquivo"] for d in report["complexidade"])
        hit, total = report.get("cobertura", {}).get(crate, [0, 0])
        cov = (f"{hit}/{total} ({ratio(hit, total):.2f}%)" if total
               else "adiada" if deferred else "não medida")
        mut = report.get("mutação", {}).get(crate, {})
        outcome = mut.get("resultado", {})
        counts = {key: outcome.get(key) for key in ("caught", "missed", "timeout", "unviable", "total_mutants")}
        rows.append(f"| {crate} | {lint} | {complexity_count} | {cov} | {counts}; saída {mut.get('saída', 'não executada')} |")
    rows += ["", f"Testes: {report.get('testes', 'não medidos')}.",
             f"Concorrência: {report.get('concorrência', 'não executada')}.",
             f"Falhas: {', '.join(report['falhas']) or 'nenhuma'}.", "",
             "Testes ignorados não foram executados. Código de teste em `tests/` e `*_tests.rs` excluído.",
             "Ciclomática por função medida pelo rust-code-analysis-cli; closures são medidas separadamente.",
             "O full coleta todos os lints com cap-lints=warn e reprova qualquer diagnóstico; o commit usa -D warnings.",
             "Miri não cobre rede/SQLite/keychain nem prova ausência de check-then-act lógico.", "",
             "## Violações de complexidade", "", "```json",
             json.dumps(report["complexidade"], ensure_ascii=False, indent=2), "```", "",
             "## Lints", "", "```json", json.dumps(report["lints"], ensure_ascii=False, indent=2), "```", ""]
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("\n".join(rows))


def verdict(report):
    """A última linha do portão e o código de saída."""
    deferred = report.get("medição", {}).get("estado") == "adiada"
    if report["falhas"]:
        return ("Portão reprovado: " + ", ".join(report["falhas"]) + "."
                + (" Cobertura adiada." if deferred else ""), 1)
    return ("Portão aprovado, com a cobertura adiada." if deferred else "Portão aprovado.", 0)


def main():
    global CRATES
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("commit", "full"), nargs="?", default="commit")
    parser.add_argument("--all", action="store_true", help="No full, mutar o workspace inteiro.")
    parser.add_argument("--report", type=Path, help="Salvar também o resultado em Markdown.")
    parser.add_argument("--mutation-budget", type=int, default=7200,
                        help="Limite de segundos por crate; execução incompleta reprova (padrão: 7200).")
    args = parser.parse_args()
    os.chdir(ROOT)
    if args.all and args.mode != "full":
        raise GateError("--all só vale no modo full.")
    if args.mode == "commit":
        if subprocess.run(["git", "diff", "--quiet"], cwd=ROOT).returncode:
            raise GateError("Há mudanças fora do staged. Prepare os arquivos antes de validar o commit.")
        if capture("git", "ls-files", "--others", "--exclude-standard"):
            raise GateError("Há arquivos não rastreados. Adicione ou ignore os arquivos antes de validar.")
    for tool in ("cargo", "rustup", "rust-code-analysis-cli", "cargo-nextest"):
        if not shutil.which(tool):
            raise GateError(f"Falta {tool}; veja a instalação no README.md.")
    # Evita que flags externas suprimam lints ou alterem a instrumentação.
    for key in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "RUSTDOCFLAGS"):
        os.environ.pop(key, None)
    os.environ["CARGO_TERM_COLOR"] = "never"
    # Before any build: a later removal would discard the helper binaries of the coverage build.
    reclaim_disk()
    os.environ.setdefault("CARGO_BUILD_JOBS", "4")
    metadata = workspace_metadata()
    graph = workspace_graph(metadata)
    CRATES = ordered(graph)
    coverage = coverage_for(args.mode)
    base = coverage.get("merge-base")
    scope = scope_for(args.mode, graph, base=base)
    targets = scope_targets(scope)
    binaries, integration_tests = workspace_binaries(metadata)
    helpers = helper_binaries(targets, binaries,
                             included_modules(crate_sources(targets or ())))
    for line in scope_lines(scope) + coverage_lines(coverage):
        say(line.replace("`", ""))
    out = ROOT / "target/quality" / time.strftime("%Y%m%d-%H%M%S")
    out.mkdir(parents=True)
    diff = out / ("base.diff" if base else "staged.diff")
    diff.write_text(staged_diff(base))
    staged_tree = capture("git", "write-tree")
    report = {"modo": args.mode, "referência": capture("git", "rev-parse", "HEAD"),
              "staged": staged_tree, "escopo": scope, "medição": coverage, "falhas": [],
              "lints": [], "complexidade": [], "binários": helpers}
    if run([sys.executable, "-m", "unittest", "discover", "-s", "scripts", "-p", "test_*.py"],
           out / "script-testes.log"):
        report["falhas"].append("regressões do script")
    fmt = run(["cargo", "fmt", "--all", "--check"], out / "fmt.log")
    if fmt:
        report["falhas"].append("formatação")
    metrics = out / "metrics"
    metrics.mkdir()
    code = run(["rust-code-analysis-cli", "-m", "-O", "json", "-p", "crates", "-o", str(metrics)],
               out / "complexidade.log")
    if code:
        raise GateError(f"Análise de complexidade falhou: {out / 'complexidade.log'}")
    report["complexidade"] = complexity(metrics)
    if report["complexidade"]:
        report["falhas"].append("complexidade")
    tests = crate_checks(args.mode, out, diff, report, targets, helpers, integration_tests,
                         coverage)
    if args.mode == "full":
        if tests == 0:
            report["mutação"] = mutations(args, out, diff)
            if any(value["saída"] != 0 for value in report["mutação"].values()):
                report["falhas"].append("mutação (sobreviventes, timeout ou execução incompleta)")
        else:
            report["falhas"].append("mutação não executada: testes falharam")
        report["concorrência"] = nightly_check(out)
        if report["concorrência"].get("saída", 0):
            report["falhas"].append("Miri")
    if args.mode == "commit" and (
        capture("git", "write-tree") != staged_tree
        or subprocess.run(["git", "diff", "--quiet"], cwd=ROOT).returncode
        or capture("git", "ls-files", "--others", "--exclude-standard")
    ):
        report["falhas"].append("arquivos alterados durante a validação; execute novamente")
    (out / "resultado.json").write_text(json.dumps(report, ensure_ascii=False, indent=2))
    summary(report, out, out / "resultado.md")
    if args.report:
        summary(report, out, args.report)
    say(f"Relatório: {out.relative_to(ROOT) / 'resultado.md'}")
    message, code = verdict(report)
    say(message)
    return code


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (GateError, OSError, subprocess.CalledProcessError) as error:
        say(f"Portão interrompido: {error}")
        sys.exit(1)
    except KeyboardInterrupt:
        say("Portão interrompido pela pessoa; nenhuma aprovação registrada.")
        sys.exit(130)
