#!/usr/bin/env python3
"""Gera o trama-remote de cada plataforma que o Trama leva aos ambientes (J10).

O Trama procura o binário da plataforma do ambiente ao lado do próprio executável, com o nome
`trama-remote-<sistema>-<arquitetura>`, como `trama-remote-linux-x86_64`. Este script compila o
crate `trama-remote` para Linux x86_64 e aarch64 pelo `cargo zigbuild`, estático com o musl, e
para macOS, e grava os binários na pasta do `trama` do mesmo perfil (`target/release/` por
padrão).

    python3 scripts/build_remote.py [--profile release|dev] [--out PASTA] [--only linux-x86_64 ...]

Precisa do `cargo-zigbuild`, do Zig e dos targets do `rustup` (`rustup target add ...`). Não roda
no portão de commit: ele só confere este script com um `cargo` falso.
"""

import argparse
import os
import platform
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

BINARY = "trama-remote"

# A plataforma, como o Trama a nomeia pelo `uname -sm`, e o target do Rust.
TARGETS = (
    ("linux-x86_64", "x86_64-unknown-linux-musl"),
    ("linux-aarch64", "aarch64-unknown-linux-musl"),
    ("macos-aarch64", "aarch64-apple-darwin"),
    ("macos-x86_64", "x86_64-apple-darwin"),
)


def profile_dir(profile):
    """A pasta de `target/` de um perfil do cargo: o `dev` fica em `debug`."""
    return "debug" if profile == "dev" else profile


def subcommand(name, host=None):
    """O `zigbuild` para o Linux e, fora do macOS, também para o macOS; no macOS, o `build`."""
    host = host or platform.system()
    if name.startswith("macos") and host == "Darwin":
        return "build"
    return "zigbuild"


def command(name, triple, profile, host=None):
    return ["cargo", subcommand(name, host), "--locked", "-p", BINARY, "--bin", BINARY,
            "--target", triple, "--profile", profile]


def build(out, profile="release", only=None, run=subprocess.run, root=ROOT, host=None):
    """Compila cada plataforma pedida e copia o binário para `out` com o nome dela. Devolve os
    caminhos gravados."""
    unknown = set(only or ()) - {name for name, _ in TARGETS}
    if unknown:
        raise SystemExit(f"plataforma desconhecida: {', '.join(sorted(unknown))}")
    out.mkdir(parents=True, exist_ok=True)
    written = []
    for name, triple in TARGETS:
        if only and name not in only:
            continue
        print(f"trama-remote para {name} ({triple})", file=sys.stderr)
        run(command(name, triple, profile, host), cwd=root, check=True)
        built = root / "target" / triple / profile_dir(profile) / BINARY
        target = out / f"{BINARY}-{name}"
        shutil.copyfile(built, target)
        os.chmod(target, 0o755)
        written.append(target)
    return written


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--profile", default="release")
    parser.add_argument("--out", type=Path,
                        help="a pasta dos binários; o padrão é a do trama do mesmo perfil")
    parser.add_argument("--only", nargs="+", metavar="PLATAFORMA")
    args = parser.parse_args(argv)
    out = args.out or ROOT / "target" / profile_dir(args.profile)
    for path in build(out, args.profile, args.only):
        print(path)
    return 0


if __name__ == "__main__":
    sys.exit(main())
