//! O `trama-remote` como processo local (Seam 3), com um checkout, um HOME e um `$SHELL` de login
//! falso temporários, sem SSH, sem Docker e sem rede.
//!
//! O processo recebe só o `PATH`, as variáveis da medição de cobertura e as que o teste dá: nada do
//! ambiente de quem roda os testes chega a ele.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

#[path = "../../../trama-acp/tests/common/xprotect.rs"]
#[allow(dead_code)]
mod xprotect;

/// Quanto um teste espera o cliente antes de desistir. Folgado para a máquina carregada: o prazo
/// só declara a falha.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// O shell de login falso: no `-lc env`, imprime o ambiente de login do arquivo `login-env` ao
/// lado dele e grava os argumentos em `login-args`; com um `login-fails` ao lado, falha, e com um
/// `login-hangs`, não termina. O mesmo texto para todo teste, para o lançador do `XProtect`.
const FAKE_SHELL: &str = "#!/bin/sh\n\
dir=$(dirname \"$0\")\n\
printf '%s\\n' \"$@\" > \"$dir/login-args\"\n\
env > \"$dir/login-shell-env\"\n\
if [ -f \"$dir/login-fails\" ]; then echo 'profile broken' >&2; exit 3; fi\n\
if [ -f \"$dir/login-hangs\" ]; then exec /bin/sleep 600; fi\n\
exec /bin/cat \"$dir/login-env\"\n";

/// Um checkout, um HOME e o shell de login falso, numa pasta temporária.
pub struct Fixture {
    dir: TempDir,
}

impl Fixture {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let fixture = Self { dir };
        fs::create_dir_all(fixture.checkout()).unwrap();
        fs::create_dir_all(fixture.home()).unwrap();
        fs::create_dir_all(fixture.shell_dir()).unwrap();
        xprotect::known_executable(&fixture.shell(), FAKE_SHELL);
        fixture.login_env(&[]);
        fixture
    }

    /// A pasta temporária inteira, fora do checkout e do HOME.
    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    pub fn checkout(&self) -> PathBuf {
        self.dir.path().join("checkout")
    }

    pub fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn shell_dir(&self) -> PathBuf {
        self.dir.path().join("shell")
    }

    /// O `$SHELL` falso.
    pub fn shell(&self) -> PathBuf {
        self.shell_dir().join("sh")
    }

    /// O ambiente que o login dá, além do `HOME` e do `PATH`, que ele sempre dá.
    pub fn login_env(&self, vars: &[(&str, &str)]) {
        let mut text = format!("HOME={}\nPATH=/usr/bin:/bin\n", self.home().display());
        for (name, value) in vars {
            writeln!(text, "{name}={value}").unwrap();
        }
        fs::write(self.shell_dir().join("login-env"), text).unwrap();
    }

    /// O que o login imprime, como está.
    pub fn login_output(&self, text: &str) {
        fs::write(self.shell_dir().join("login-env"), text).unwrap();
    }

    /// Faz o login falhar.
    pub fn break_login(&self) {
        fs::write(self.shell_dir().join("login-fails"), "").unwrap();
    }

    /// Faz o login não terminar.
    pub fn hang_login(&self) {
        fs::write(self.shell_dir().join("login-hangs"), "").unwrap();
    }

    /// Os argumentos com que o cliente rodou o shell de login, um por linha.
    pub fn login_args(&self) -> Option<String> {
        fs::read_to_string(self.shell_dir().join("login-args")).ok()
    }

    /// O ambiente com que o shell de login rodou.
    pub fn login_shell_env(&self) -> String {
        fs::read_to_string(self.shell_dir().join("login-shell-env")).unwrap()
    }

    /// Grava um arquivo do checkout.
    pub fn write(&self, path: &str, text: &str) {
        write(&self.checkout(), path, text);
    }

    /// Grava um arquivo do HOME.
    pub fn write_home(&self, path: &str, text: &str) {
        write(&self.home(), path, text);
    }

    pub fn read(&self, path: &str) -> String {
        fs::read_to_string(self.checkout().join(path)).unwrap()
    }

    /// O cliente com o HOME e o `$SHELL` da sessão apontados para a pasta temporária.
    pub fn spawn(&self) -> Remote {
        self.spawn_with(&[])
    }

    /// Como [`Fixture::spawn`], com estas variáveis a mais na sessão.
    pub fn spawn_with(&self, vars: &[(&str, &str)]) -> Remote {
        let mut command = Command::new(env!("CARGO_BIN_EXE_trama-remote"));
        command
            .env_clear()
            .envs(std::env::vars().filter(|(name, _)| inherited(name)))
            .env("HOME", self.home())
            .env("SHELL", self.shell())
            .envs(vars.iter().copied())
            .current_dir(self.home())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = command.spawn().unwrap();
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().unwrap()).lines();
        Remote {
            child,
            stdin,
            stdout,
            next: 0,
        }
    }

    /// Os parâmetros do `initialize` de um ambiente SSH neste checkout, sem nada a mais.
    pub fn params(&self) -> Value {
        json!({
            "protocol_version": 1,
            "trama_version": "0.1.0",
            "kind": "ssh",
            "root": self.checkout(),
        })
    }

    /// Um cliente que já respondeu ao `initialize` com estes parâmetros.
    pub async fn initialized(&self, params: Value) -> Remote {
        let mut remote = self.spawn();
        let reply = remote.request("initialize", params).await;
        assert!(reply.get("result").is_some(), "{reply}");
        remote
    }
}

pub fn write(root: &Path, path: &str, text: &str) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

/// As variáveis do ambiente de quem roda os testes que chegam ao processo: o `PATH` e as que a
/// medição de cobertura usa para gravar os perfis do binário.
fn inherited(name: &str) -> bool {
    name == "PATH" || name.starts_with("LLVM_") || name.starts_with("CARGO_LLVM_COV")
}

/// O cliente rodando, com a entrada e a saída dele.
pub struct Remote {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: Lines<BufReader<ChildStdout>>,
    next: u64,
}

impl Remote {
    /// Manda uma linha como está.
    pub async fn send_line(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().unwrap();
        stdin.write_all(line.as_bytes()).await.unwrap();
        stdin.write_all(b"\n").await.unwrap();
        stdin.flush().await.unwrap();
    }

    /// Manda um pedido e devolve o `id` dele.
    pub async fn send(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = json!(self.next);
        let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.send_line(&line.to_string()).await;
        id
    }

    /// Manda uma notificação.
    pub async fn notify(&mut self, method: &str, params: Value) {
        let line = json!({"jsonrpc": "2.0", "method": method, "params": params});
        self.send_line(&line.to_string()).await;
    }

    /// A próxima mensagem do cliente.
    pub async fn receive(&mut self) -> Value {
        let line = tokio::time::timeout(PATIENCE, self.stdout.next_line())
            .await
            .expect("o cliente não respondeu")
            .unwrap()
            .expect("a saída do cliente fechou");
        serde_json::from_str(&line).unwrap()
    }

    /// Manda o pedido e devolve a resposta inteira, conferindo o `id`.
    pub async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.send(method, params).await;
        let reply = self.receive().await;
        assert_eq!(reply["id"], id, "{reply}");
        assert_eq!(reply["jsonrpc"], "2.0", "{reply}");
        reply
    }

    /// O `result` do pedido, que precisa ter dado certo.
    pub async fn call(&mut self, method: &str, params: Value) -> Value {
        let reply = self.request(method, params).await;
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].clone()
    }

    /// O resultado de uma tool, com o `input` dela.
    pub async fn tool(&mut self, method: &str, input: Value) -> Value {
        self.call(method, json!({ "input": input })).await
    }

    /// O texto do terminal para o comando.
    pub async fn run(&mut self, command: &str) -> String {
        let result = self
            .tool("terminal/run", json!({ "command": command }))
            .await;
        result["content"].as_str().unwrap().to_owned()
    }

    /// Fecha a entrada do cliente.
    pub fn close(&mut self) {
        self.stdin = None;
    }

    /// Espera o cliente sair.
    pub async fn exit(&mut self) -> ExitStatus {
        tokio::time::timeout(PATIENCE, self.child.wait())
            .await
            .expect("o cliente não saiu")
            .unwrap()
    }

    /// Se a saída do cliente fechou sem mais nenhuma mensagem.
    pub async fn stdout_closed(&mut self) -> bool {
        tokio::time::timeout(PATIENCE, self.stdout.next_line())
            .await
            .expect("a saída do cliente não fechou")
            .unwrap()
            .is_none()
    }
}

impl Drop for Remote {
    /// Fecha a entrada e espera o cliente sair sozinho, para ele gravar o perfil da medição de
    /// cobertura, que um `SIGKILL` perderia.
    fn drop(&mut self) {
        self.stdin = None;
        let start = std::time::Instant::now();
        while matches!(self.child.try_wait(), Ok(None)) && start.elapsed() < PATIENCE {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
