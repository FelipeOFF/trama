#!/bin/sh
# Nextest setup script: isolate Git even in subprocesses that discard GIT_*.
set -eu
script_dir=$(CDPATH= cd "$(dirname "$0")" && pwd -P)
{
    printf 'GIT_CONFIG_GLOBAL=/dev/null\nGIT_CONFIG_NOSYSTEM=1\n'
    printf 'TRAMA_NEXTEST_HOME=%s\n' "${HOME:-}"
    printf 'PATH=%s/nextest-bin:%s\n' "$script_dir" "$PATH"
} >> "$NEXTEST_ENV"
