#!/usr/bin/env bash
# The autospec flow with an external reviewer. Claude Code (Opus 5.5, from .autospec/config.yml)
# runs the autospec stages; once the implement stage passes, Codex (GPT 6.2 Sol) reviews the
# whole diff, fixes what it finds and commits through the gate. When Codex is missing or out of
# quota, Kimi K2.8 does the same. Usage and settings: docs/autospec.md.
set -euo pipefail

usage() {
    cat <<'EOF'
Uso:
  scripts/autospec_cycle.sh all "<descrição>" [--base <ref>]
  scripts/autospec_cycle.sh implement [<spec>] [--base <ref>]
  scripts/autospec_cycle.sh review [<spec>] [--base <ref>]

all        roda specify → plan → tasks → implement e, se passar, o review.
implement  roda o implement da spec (a da branch atual, se omitida) e, se passar, o review.
review     só o review.

--base     a base do diff e da cobertura (padrão: $AUTOSPEC_REVIEW_BASE ou main).
EOF
}

mode=${1:-}
[ $# -gt 0 ] && shift
base=${AUTOSPEC_REVIEW_BASE:-main}
reviewer_choice=${AUTOSPEC_REVIEWER:-auto}
codex_model=${AUTOSPEC_REVIEW_CODEX_MODEL:-gpt-6.2-sol}
kimi_model=${AUTOSPEC_REVIEW_KIMI_MODEL:-kimi-code/kimi-for-coding}
kimi_continues=${AUTOSPEC_REVIEW_KIMI_CONTINUES:-3}

args=()
while [ $# -gt 0 ]; do
    case $1 in
        --base) base=${2:?--base precisa de uma ref}; shift 2 ;;
        --base=*) base=${1#--base=}; shift ;;
        -h|--help) usage; exit 0 ;;
        *) args+=("$1"); shift ;;
    esac
done

case $mode in
    all|implement|review) ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; exit 2 ;;
esac

root=$(git rev-parse --show-toplevel)
cd "$root"

die() { echo "autospec_cycle: $*" >&2; exit 1; }

git rev-parse --quiet --verify "$base^{commit}" >/dev/null || die "a base '$base' não existe."

# The spec directory: the one named, or the one of the spec/<name> branch autospec created,
# or the spec whose tasks.yaml changed last.
spec_dir() {
    local want=${1:-} matches=()
    if [ -z "$want" ]; then
        local branch
        branch=$(git rev-parse --abbrev-ref HEAD)
        case $branch in spec/*) want=${branch#spec/} ;; esac
    fi
    if [ -n "$want" ]; then
        shopt -s nullglob
        matches=(specs/"$want"*/)
        shopt -u nullglob
        [ ${#matches[@]} -eq 1 ] || die "esperava uma spec para '$want' em specs/, achei ${#matches[@]}."
        echo "${matches[0]%/}"
        return
    fi
    local latest
    latest=$(ls -t specs/*/tasks.yaml 2>/dev/null | head -n 1 || true)
    [ -n "$latest" ] || die "nenhuma spec com tasks.yaml em specs/."
    dirname "$latest"
}

render_prompt() {
    local reviewer=$1 coauthor=$2 content
    content=$(cat .autospec/review/reviewer-prompt.md)
    content=${content//'{{REVIEWER}}'/$reviewer}
    content=${content//'{{COAUTHOR}}'/$coauthor}
    content=${content//'{{REPO}}'/$root}
    content=${content//'{{BRANCH}}'/$(git rev-parse --abbrev-ref HEAD)}
    content=${content//'{{BASE}}'/$base}
    content=${content//'{{SPEC_DIR}}'/$spec}
    content=${content//'{{REPORT}}'/$report}
    printf '%s\n' "$content" > "$prompt"
}

out_of_quota() {
    grep -qiE 'usage limit|rate[ _-]?limit|(^|[^0-9])429([^0-9]|$)|quota|exceeded your' "$1"
}

# 0: reviewed. 2: unavailable or out of quota, try the next reviewer. 1: failed.
run_codex() {
    command -v codex >/dev/null || { echo "Codex não está instalado."; return 2; }
    render_prompt "Codex, GPT 6.2 Sol" "Codex <noreply@openai.com>"
    local log="$logs/$stamp-codex.log"
    echo "Review com o Codex ($codex_model); log em $log"
    if codex exec -m "$codex_model" -s danger-full-access -c approval_policy=never -C "$root" \
        -o "$logs/$stamp-codex-result.md" - < "$prompt" > "$log" 2>&1; then
        return 0
    fi
    if out_of_quota "$log"; then
        echo "O Codex está sem cota."
        return 2
    fi
    echo "O Codex falhou; veja $log." >&2
    return 1
}

run_kimi() {
    command -v kimi >/dev/null || { echo "Kimi não está instalado."; return 2; }
    render_prompt "Kimi K2.8" "Kimi K2.8 <noreply@moonshot.ai>"
    local log="$logs/$stamp-kimi.log" round=0
    echo "Review com o Kimi ($kimi_model); log em $log"
    kimi -m "$kimi_model" -p "$(cat "$prompt")" > "$log" 2>&1 || true
    # In prompt mode Kimi stops at its step limit; it carries on from the same session.
    while [ ! -s "$report" ] && [ "$round" -lt "$kimi_continues" ]; do
        out_of_quota "$log" && { echo "O Kimi está sem cota."; return 2; }
        round=$((round + 1))
        kimi -c -p "Continue de onde parou." >> "$log" 2>&1 || true
    done
    [ -s "$report" ] && return 0
    out_of_quota "$log" && { echo "O Kimi está sem cota."; return 2; }
    echo "O Kimi terminou sem escrever $report; veja $log." >&2
    return 1
}

# A reviewer's report never carries a session id (CLAUDE.md).
scrub_report() {
    [ -f "$report" ] || return 0
    local clean
    clean=$(grep -viE 'resume this session|kimi (-S|--session)|codex resume|session[ _-]?id' \
        "$report" || true)
    printf '%s\n' "$clean" > "$report"
}

review() {
    spec=$(spec_dir "${1:-}")
    report="$spec/review.md"
    logs=.autospec/tmp/review
    mkdir -p "$logs"
    stamp=$(date +%Y%m%d-%H%M%S)
    prompt="$logs/$stamp-prompt.md"
    rm -f "$report"

    local order status=2 who
    case $reviewer_choice in
        auto) order=(codex kimi) ;;
        codex|kimi) order=("$reviewer_choice") ;;
        *) die "AUTOSPEC_REVIEWER deve ser auto, codex ou kimi." ;;
    esac
    for who in "${order[@]}"; do
        status=0
        "run_$who" || status=$?
        [ "$status" -eq 2 ] && continue
        break
    done
    scrub_report
    case $status in
        0) echo "Revisado por: $who. Relatório: $report" ;;
        2) die "nenhum reviewer disponível (Codex e Kimi sem cota ou ausentes)." ;;
        *) exit "$status" ;;
    esac
}

case $mode in
    all)
        [ ${#args[@]} -ge 1 ] || die "all precisa da descrição da feature."
        autospec all "${args[0]}"
        review
        ;;
    implement)
        autospec implement ${args[@]+"${args[@]}"}
        review "${args[0]:-}"
        ;;
    review)
        review "${args[0]:-}"
        ;;
esac
