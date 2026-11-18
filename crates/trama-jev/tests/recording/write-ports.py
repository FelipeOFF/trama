"""Writes the rust-anything bridge ports: each export delegates to trama-jev through the replay
adapter that the crate's own fixture test uses."""
import sys
from pathlib import Path

rust_dir = Path(sys.argv[1])
crate = Path(sys.argv[2]).resolve()
replay = crate / "tests/replay/mod.rs"

units = {
    "state": ("src/state.ts", False, [
        ("estimateTokens", 28, ["text"]),
        ("truncate", 40, ["text", "limit"]),
        ("isPinned", 50, ["index", "total", "preserve_recent_messages"]),
        ("collectToolCalls", 62, ["messages", "preserve_recent_messages"]),
        ("goalFromMessages", 174, ["messages"]),
        ("fitState", 195, ["messages", "calls", "options"]),
    ]),
    "compact": ("src/compact.ts", False, [
        ("resolveOptions", 33, ["options"]),
        ("questionsFor", 56, ["call"]),
        ("batchCalls", 73, ["calls", "state_tokens", "options"]),
        ("decideCall", 101, ["call", "answer", "options"]),
        ("applyDecisions", 149, ["messages", "decisions", "calls", "head_chars"]),
        ("messageChars", 228, ["message"]),
        ("reductionRatio", 241, ["result"]),
    ]),
    "request": ("src/request.ts", False, [
        ("buildJevRequest", 17, ["params", "state", "questions"]),
        ("parseJevResponse", 42, ["status", "ok", "text"]),
        ("noulAnswer", 69, ["answers", "name"]),
    ]),
    "harness": ("harness/index.ts", True, [
        ("compactScripted", 49, ["messages", "options", "jev"]),
        ("clientAsk", 83, ["options", "state", "questions", "reply"]),
        ("compactMessagesScripted", 100, ["messages", "options", "reply", "jev"]),
    ]),
}

def snake(name):
    out = ""
    for c in name:
        out += "_" + c.lower() if c.isupper() else c
    return out

for unit, (source, is_async, fns) in units.items():
    lines = [
        f"//! The Rust port of `{source}`: every export runs the `trama-jev` crate through the replay",
        "//! adapter of its fixture test, which reads the arguments as JS does and writes the result",
        "//! in the recording's format.",
        "",
        "#![forbid(unsafe_code)]",
        "",
        "use serde_json::Value;",
        "",
        f'#[path = "{replay}"]',
        "#[allow(dead_code)]",
        "mod replay;",
        "",
    ]
    for name, line, params in fns:
        args = ", ".join(f"{p}: Value" for p in params)
        values = ", ".join(params)
        kw = "async " if is_async else ""
        call = (f"replay::call_async(\"{name}\", &[{values}]).await" if is_async
                else f"replay::call(\"{name}\", &[{values}])")
        lines += [
            f"/// Port of `{name}` (`{source}:{line}`).",
            f"pub {kw}fn {snake(name)}({args}) -> Result<Value, String> {{",
            f"    {call}.unwrap_or_else(|| Err(\"{name} is not in the replay adapter\".to_owned()))",
            "}",
            "",
        ]
    (rust_dir / f"{unit}-rs/src/port.rs").write_text("\n".join(lines))
    toml = rust_dir / f"{unit}-rs/Cargo.toml"
    text = toml.read_text()
    if "trama-jev" not in text:
        text = text.replace("[dependencies]\n", f'[dependencies]\ntrama-jev = {{ path = "{crate}" }}\n')
        toml.write_text(text)
    print(unit, "ok")
