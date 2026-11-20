//! O laboratório dos testes do spike #78 com agentes reais (seam 4).
//!
//! Cada teste monta um [`Lab`]: uma pasta temporária com o HOME da pessoa, o checkout, os logs e os
//! scripts que os agentes rodam (o hook, o servidor MCP stdio e o `security` falso). O agente sobe
//! com esse HOME, sem chave de provider, com o `security` falso à frente no PATH, para nunca chegar
//! ao keychain de verdade, e com o proxy do [`http::Proxy`], que só deixa passar `127.0.0.1`.
//!
//! Os executáveis vêm de variáveis de ambiente, nunca do registry nem do npm. Sem a variável, o
//! teste avisa e passa sem subir nada.

// Cada arquivo de teste usa só uma parte deste módulo.
#![allow(dead_code, unused_imports)]

pub mod http;
pub mod peer;

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

pub use http::{FakeGemini, McpHttp, Proxy};
pub use peer::Peer;

/// O executável do Claude Agent (`claude-agent-acp`), por caminho absoluto.
pub const CLAUDE_ENV: &str = "TRAMA_SPIKE_CLAUDE_ACP";
/// O executável do Gemini CLI (`gemini`, ou o `bundle/gemini.js` dele), por caminho absoluto.
pub const GEMINI_ENV: &str = "TRAMA_SPIKE_GEMINI";
/// O executável do Antigravity CLI (`agy`), por caminho absoluto.
pub const AGY_ENV: &str = "TRAMA_SPIKE_AGY";
/// O `node` que roda os agentes em JavaScript, por caminho absoluto. A pasta dele entra no PATH.
pub const NODE_ENV: &str = "TRAMA_SPIKE_NODE";

/// Quanto um pedido ao agente real pode demorar.
pub const PATIENCE: Duration = Duration::from_secs(120);

const SECURITY: &str = r#"#!/bin/sh
# O keychain falso do spike: registra a chamada e responde como um keychain vazio.
printf '%s\n' "$*" >> "$SPIKE_SECURITY_LOG"
case "$1" in
  find-generic-password|find-internet-password)
    echo "security: SecKeychainSearchCopyNext: The specified item could not be found in the keychain." >&2
    exit 44 ;;
  show-keychain-info) exit 0 ;;
  -i) cat > /dev/null; exit 1 ;;
  *) exit 1 ;;
esac
"#;

const HOOK: &str = r#"#!/bin/sh
# O hook do spike: registra o rótulo, o evento, a sessão e o HOME de cada execução.
input=$(cat)
event=$(printf '%s' "$input" | sed -n 's/.*"hook_event_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)
session=$(printf '%s' "$input" | sed -n 's/.*"session_id"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)
printf '%s\t%s\t%s\t%s\n' "$2" "$event" "$session" "$HOME" >> "$1"
"#;

const MCP: &str = r#"#!/bin/sh
# O servidor MCP stdio do spike: registra o início e cada pedido, e oferece uma tool.
log=$1
name=$2
printf 'start\t%s\t%s\n' "$name" "$HOME" >> "$log"
while IFS= read -r line; do
  method=$(printf '%s' "$line" | sed -n 's/.*"method"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p')
  id=$(printf '%s' "$line" | sed -n -e 's/.*"id"[[:space:]]*:[[:space:]]*\([0-9][0-9]*\).*/\1/p' -e 's/.*"id"[[:space:]]*:[[:space:]]*\("[^"]*"\).*/\1/p')
  printf 'request\t%s\t%s\n' "$name" "$method" >> "$log"
  [ -n "$id" ] || continue
  case $method in
    initialize)
      version=$(printf '%s' "$line" | sed -n 's/.*"protocolVersion"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p')
      result="{\"protocolVersion\":\"${version:-2025-06-18}\",\"capabilities\":{\"tools\":{}},\"serverInfo\":{\"name\":\"$name\",\"version\":\"0.0.1\"}}" ;;
    tools/list)
      result="{\"tools\":[{\"name\":\"ping_$name\",\"description\":\"pong\",\"inputSchema\":{\"type\":\"object\",\"properties\":{}}}]}" ;;
    tools/call)
      result="{\"content\":[{\"type\":\"text\",\"text\":\"pong from $name\"}]}" ;;
    *)
      printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32601,"message":"unknown"}}\n' "$id"
      continue ;;
  esac
  printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$result"
done
"#;

/// O executável que `variable` aponta, ou `None` com um aviso quando ela falta.
pub fn executable(variable: &str) -> Option<PathBuf> {
    let Some(value) = std::env::var_os(variable) else {
        let _ = writeln!(
            std::io::stderr(),
            "{variable} is not set; skipping the real agent spike test"
        );
        return None;
    };
    let path = PathBuf::from(value);
    assert!(
        path.is_absolute(),
        "{variable} precisa ser um caminho absoluto: {}",
        path.display()
    );
    Some(path)
}

/// Uma execução de hook, como o script do spike a registrou.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookRun {
    pub label: String,
    pub event: String,
    pub session: String,
    pub home: String,
}

/// A pasta temporária de um teste: HOME, checkout, logs e scripts.
#[derive(Debug)]
pub struct Lab {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Lab {
    /// Um laboratório novo, com o checkout num repositório git vazio.
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for sub in ["home", "checkout", "logs", "bin", "tmp"] {
            std::fs::create_dir_all(root.join(sub)).unwrap();
        }
        let lab = Self { _dir: dir, root };
        lab.script("bin/security", SECURITY);
        lab.script("bin/hook.sh", HOOK);
        lab.script("bin/mcp.sh", MCP);
        let status = std::process::Command::new("git")
            .args(["init", "-q"])
            .arg(lab.checkout())
            .status()
            .unwrap();
        assert!(status.success(), "o git init do checkout falhou");
        lab
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    pub fn checkout(&self) -> PathBuf {
        self.root.join("checkout")
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    /// Grava `value` como JSON em `relative`, criando as pastas.
    pub fn json(&self, relative: &str, value: &Value) -> PathBuf {
        self.text(relative, &serde_json::to_string_pretty(value).unwrap())
    }

    /// Grava `text` em `relative`, criando as pastas.
    pub fn text(&self, relative: &str, text: &str) -> PathBuf {
        let path = self.root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    fn script(&self, relative: &str, text: &str) {
        use std::os::unix::fs::PermissionsExt as _;
        let path = self.text(relative, text);
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// O comando de um hook que registra `label`. O mesmo rótulo dá o mesmo comando, que é o que o
    /// agente compara para achar o mesmo hook.
    pub fn hook(&self, label: &str) -> String {
        format!(
            "/bin/sh {} {} {label}",
            self.path("bin/hook.sh").display(),
            self.path("logs/hooks.log").display()
        )
    }

    /// O comando e os argumentos de um servidor MCP stdio que se registra como `label`.
    pub fn server(&self, label: &str) -> (String, Vec<String>) {
        (
            "/bin/sh".to_owned(),
            vec![
                self.path("bin/mcp.sh").display().to_string(),
                self.path("logs/mcp.log").display().to_string(),
                label.to_owned(),
            ],
        )
    }

    /// As execuções de hook até aqui.
    pub fn hooks(&self) -> Vec<HookRun> {
        self.log("logs/hooks.log")
            .iter()
            .filter_map(|line| {
                let mut fields = line.split('\t').map(str::to_owned);
                Some(HookRun {
                    label: fields.next()?,
                    event: fields.next()?,
                    session: fields.next()?,
                    home: fields.next()?,
                })
            })
            .collect()
    }

    /// Quantas vezes cada `(evento, rótulo)` rodou.
    pub fn hook_counts(&self) -> BTreeMap<(String, String), usize> {
        let mut counts = BTreeMap::new();
        for run in self.hooks() {
            *counts.entry((run.event, run.label)).or_insert(0) += 1;
        }
        counts
    }

    /// Quantas vezes cada servidor MCP stdio subiu.
    pub fn server_starts(&self) -> BTreeMap<String, usize> {
        let mut starts = BTreeMap::new();
        for line in self.log("logs/mcp.log") {
            let mut fields = line.split('\t');
            if fields.next() == Some("start")
                && let Some(name) = fields.next()
            {
                *starts.entry(name.to_owned()).or_insert(0) += 1;
            }
        }
        starts
    }

    /// Os HOMEs que os hooks e os servidores MCP viram.
    pub fn homes_seen(&self) -> Vec<String> {
        let mut homes: Vec<String> = self.hooks().into_iter().map(|run| run.home).collect();
        homes.extend(self.log("logs/mcp.log").iter().filter_map(|line| {
            let mut fields = line.split('\t');
            (fields.next() == Some("start"))
                .then(|| fields.nth(1).map(str::to_owned))
                .flatten()
        }));
        homes.sort();
        homes.dedup();
        homes
    }

    /// Confere que tudo o que o agente rodou viu o HOME do laboratório, e que algo rodou.
    pub fn assert_isolated(&self) {
        let homes = self.homes_seen();
        let home = self.home().display().to_string();
        assert!(
            !homes.is_empty(),
            "nenhum hook nem servidor registrou o HOME"
        );
        assert_eq!(homes, vec![home], "um processo do agente viu outro HOME");
    }

    /// As linhas de um log do laboratório, ou nenhuma se ele não existe.
    pub fn log(&self, relative: &str) -> Vec<String> {
        std::fs::read_to_string(self.root.join(relative))
            .map(|text| text.lines().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    /// O ambiente inteiro do agente: o HOME do laboratório, o `security` falso à frente no PATH,
    /// o proxy local e nenhuma chave de provider.
    pub fn environment(&self, proxy: &Proxy) -> BTreeMap<String, String> {
        let mut path = vec![self.path("bin").display().to_string()];
        if let Some(node) = std::env::var_os(NODE_ENV) {
            let node = PathBuf::from(node);
            if let Some(dir) = node.parent() {
                path.push(dir.display().to_string());
            }
        }
        path.extend(["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(str::to_owned));
        let mut env = BTreeMap::new();
        let proxy = proxy.url();
        for (key, value) in [
            ("HOME", self.home().display().to_string()),
            (
                "USER",
                std::env::var("USER").unwrap_or_else(|_| "spike".to_owned()),
            ),
            ("LANG", "en_US.UTF-8".to_owned()),
            ("TMPDIR", self.path("tmp").display().to_string()),
            ("PATH", path.join(":")),
            (
                "SPIKE_SECURITY_LOG",
                self.path("logs/security.log").display().to_string(),
            ),
            ("HTTPS_PROXY", proxy.clone()),
            ("HTTP_PROXY", proxy),
            ("NO_PROXY", "127.0.0.1,localhost".to_owned()),
            ("no_proxy", "127.0.0.1,localhost".to_owned()),
        ] {
            env.insert(key.to_owned(), value);
        }
        env
    }
}

impl Default for Lab {
    fn default() -> Self {
        Self::new()
    }
}

/// O programa e os argumentos que sobem `executable`: um `.js` roda com o `node` de [`NODE_ENV`].
pub fn launch(executable: &Path, args: &[&str]) -> (PathBuf, Vec<String>) {
    let mut argv: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    if executable
        .extension()
        .is_some_and(|extension| extension == "js")
    {
        let node = std::env::var_os(NODE_ENV).map_or_else(
            || panic!("{NODE_ENV} precisa apontar o node para rodar um .js"),
            PathBuf::from,
        );
        argv.insert(0, executable.display().to_string());
        return (node, argv);
    }
    (executable.to_owned(), argv)
}
