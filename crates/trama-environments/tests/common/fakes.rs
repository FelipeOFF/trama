//! Os `ssh`, `docker`, `podman`, `devcontainer`, `ssh-agent` e `ssh-add` falsos do Seam 4, na
//! frente do `PATH`, pelo lançador do `XProtect`. Cada um grava os argumentos, a pasta e o
//! ambiente de cada chamada em `bin/calls/<programa>-<n>/`, e os comandos do lado de lá rodam como
//! processos locais numa pasta home "remota", sem nada do ambiente do Trama, como o `trama-remote`
//! de verdade rodaria.
//!
//! - O `ssh` emula a mestra por um arquivo no `ControlPath` (`-O check` e `-O exit` olham para
//!   ele), confere a chave do host do arquivo `host-key` no `UserKnownHostsFile` pelo
//!   `HostKeyAlias`, grava a chave na conexão sem autenticação, pede a senha ao `SSH_ASKPASS` e
//!   confere a chave carregada no agente. Uma chamada sem mestra falha, como um `BatchMode` sem
//!   credencial. A entrada de uma sessão (um comando com `exec `) fica em `stdin` da chamada, e a
//!   saída dela passa por um repasse que derruba a sessão, sem entregar a resposta, na primeira
//!   linha depois de [`Fakes::drop_session`].
//! - Com `-F`, o `ssh` lê o `ControlPath`, o `UserKnownHostsFile` e o `HostKeyAlias` do bloco
//!   `Host` do destino no arquivo, como o `ssh_config` do turno ACP.
//! - O `docker` (e o `podman`) faz o `cp` como uma cópia local e o `exec` no container de
//!   `container`; o `devcontainer` faz o `exec` na pasta de `devcontainer-folder`.
//! - O `ssh-agent` cria o socket e fica vivo até ser morto; o `ssh-add` confere a chave da
//!   entrada contra `key-hex` e marca o socket como carregado.
//!
//! Este arquivo é incluído pelo caminho nos testes do `trama-environments`, do `trama-runtime` e do
//! `trama-cli`, ao lado do `xprotect.rs`.

#![allow(dead_code)]

use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::xprotect;

/// A chave de host que o servidor falso mostra.
pub const HOST_KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";

/// Outra chave, a de um servidor trocado.
pub const OTHER_HOST_KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGrgy8yJm8EI3c4dbhVSaqSzbFALFBjqNkCkkp6bmo3Q";

/// O começo de toda chamada: grava os argumentos, a pasta e o ambiente.
const RECORD: &str = r#"#!/bin/sh
dir=$(dirname "$0")
name=$(basename "$0")
mkdir -p "$dir/calls"
i=0
while ! mkdir "$dir/calls/$name-$i" 2>/dev/null; do i=$((i+1)); done
call="$dir/calls/$name-$i"
printf '%s\n' "$@" > "$call/args"
pwd > "$call/cwd"
env > "$call/env"
remote=$(cat "$dir/remote-home")
run() {
  cd "$remote" || exit 97
  if [ -f "$dir/noisy" ]; then printf '%s\n' 'Darwin bogus' '/home/ruido' 'Bem-vindo ao servidor'; fi
  shell=/bin/sh
  if [ -f "$dir/remote-shell" ]; then shell=$(cat "$dir/remote-shell"); fi
  env -i HOME="$remote" PATH="$dir/remote-bin:/usr/bin:/bin" SHELL="$shell" ${LLVM_PROFILE_FILE:+LLVM_PROFILE_FILE="$LLVM_PROFILE_FILE"} "$@"
}
relay() {
  while IFS= read -r line; do
    if [ -f "$dir/drop-session" ]; then rm -f "$dir/drop-session"; exit 0; fi
    printf '%s\n' "$line"
  done
}
session() {
  case "$*" in
    *"exec "*)
      exec 3>&1 4<&0 1>/dev/null 0</dev/null
      tee "$call/stdin" <&4 3>&- 4<&- | run "$@" 3>&- 4<&- | relay >&3 3>&- 4<&- &
      exec 3>&- 4<&-
      wait ;;
    *) run "$@" ;;
  esac
}
"#;

const SSH: &str = r#"control=; master=; persist=; known=; alias=; noauth=; op=; config=
while [ $# -gt 0 ]; do
  case "$1" in
    -F) config=$2; shift 2 ;;
    -o)
      case "$2" in
        ControlPath=*) control=${2#ControlPath=} ;;
        ControlMaster=yes) master=1 ;;
        ControlPersist=*) persist=${2#ControlPersist=} ;;
        UserKnownHostsFile=*) known=${2#UserKnownHostsFile=} ;;
        HostKeyAlias=*) alias=${2#HostKeyAlias=} ;;
        PreferredAuthentications=none) noauth=1 ;;
      esac
      shift 2 ;;
    -O) op=$2; shift 2 ;;
    -*) shift ;;
    *) break ;;
  esac
done
dest=$1; shift
if [ -n "$config" ]; then
  option() { awk -v h="$dest" -v k="$1" '$1=="Host"{on=($2==h); next} on && $1==k{print $2}' "$config" | tr -d '"'; }
  control=$(option ControlPath); known=$(option UserKnownHostsFile); alias=$(option HostKeyAlias)
fi
key=$(cat "$dir/host-key")
case "$op" in
  check) if [ -e "$control" ] && kill -0 "$(cat "$control")" 2>/dev/null; then echo "Master running (pid=$(cat "$control"))" >&2; exit 0; fi
    echo "Control socket connect($control): Connection refused" >&2; exit 255 ;;
  exit) if [ -e "$control" ] && kill -0 "$(cat "$control")" 2>/dev/null; then kill "$(cat "$control")"; rm -f "$control"; echo "Exit request sent." >&2; exit 0; fi
    exit 255 ;;
esac
if [ -f "$dir/unreachable" ]; then echo "ssh: connect to host $dest port 22: Connection refused" >&2; exit 255; fi
if [ -n "$noauth" ]; then
  printf '%s %s\n' "$alias" "$key" >> "$known"
  echo "$dest: Permission denied (publickey,password)." >&2
  exit 255
fi
if ! grep -qxF "$alias $key" "$known" 2>/dev/null; then
  echo "Host key verification failed." >&2
  exit 255
fi
if [ -n "$master" ]; then
  if [ -f "$dir/password-hex" ]; then
    if [ "$SSH_ASKPASS_REQUIRE" != force ]; then echo "$dest: Permission denied (password)." >&2; exit 255; fi
    password=$("$SSH_ASKPASS" "$dest's password: ")
    got=$(printf '%s' "$password" | od -An -tx1 | tr -d ' \n')
    : > "$call/askpass"
    if [ "$got" != "$(cat "$dir/password-hex")" ]; then echo "$dest: Permission denied (password)." >&2; exit 255; fi
  fi
  if [ -f "$dir/key-hex" ] && [ ! -f "$SSH_AUTH_SOCK.loaded" ]; then
    echo "$dest: Permission denied (publickey)." >&2
    exit 255
  fi
  printf '%s\n' "$$" >> "$dir/masters"
  if [ "$persist" = no ]; then
    printf '%s' "$$" > "$control"
  else
    sleep 600 </dev/null >/dev/null 2>&1 &
    printf '%s' "$!" > "$control"
    printf '%s\n' "$!" >> "$dir/masters"
  fi
  run sh -c "$*"
  exit $?
fi
if [ ! -e "$control" ] || ! kill -0 "$(cat "$control")" 2>/dev/null; then echo "$dest: Permission denied (publickey)." >&2; exit 255; fi
session sh -c "$*"
"#;

const DOCKER: &str = r#"sub=$1; shift
case "$sub" in
  cp) cp "$1" "${2#*:}" ;;
  exec)
    while [ $# -gt 0 ]; do case "$1" in -*) shift ;; *) break ;; esac; done
    container=$1; shift
    if [ "$container" != "$(cat "$dir/container")" ]; then echo "Error: No such container: $container" >&2; exit 1; fi
    session "$@" ;;
  *) echo "unexpected $sub" >&2; exit 1 ;;
esac
"#;

const DEVCONTAINER: &str = r#"sub=$1; shift
folder=
while [ $# -gt 0 ]; do
  case "$1" in
    --workspace-folder) folder=$2; shift 2 ;;
    -*) shift ;;
    *) break ;;
  esac
done
if [ "$sub" != exec ] || [ "$folder" != "$(cat "$dir/devcontainer-folder")" ]; then echo "no devcontainer at $folder" >&2; exit 1; fi
session "$@"
"#;

const SSH_AGENT: &str = r#"sock=
while [ $# -gt 0 ]; do case "$1" in -a) sock=$2; shift 2 ;; *) shift ;; esac; done
: > "$sock"
printf '%s\n' "$$" > "$call/pid"
echo "SSH_AUTH_SOCK=$sock; export SSH_AUTH_SOCK;"
echo "echo Agent pid $$;"
exec sleep 600
"#;

const SSH_ADD: &str = r#"got=$(od -An -tx1 | tr -d ' \n')
if [ "$got" != "$(cat "$dir/key-hex")" ]; then echo "Error loading key \"(stdin)\": invalid format" >&2; exit 1; fi
: > "$SSH_AUTH_SOCK.loaded"
echo "Identity added: (stdin)" >&2
"#;

/// Uma chamada a um programa falso.
#[derive(Debug, Clone)]
pub struct Call {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<String>,
    pub dir: PathBuf,
}

impl Call {
    /// O valor da variável no ambiente da chamada.
    pub fn var(&self, name: &str) -> Option<String> {
        let prefix = format!("{name}=");
        self.env
            .iter()
            .find_map(|line| line.strip_prefix(&prefix).map(str::to_owned))
    }

    /// Se a chamada leva a opção `-o NOME=…`, e o valor.
    pub fn option(&self, name: &str) -> Option<String> {
        let prefix = format!("{name}=");
        self.args
            .windows(2)
            .find_map(|pair| {
                (pair[0] == "-o")
                    .then(|| pair[1].strip_prefix(&prefix))
                    .flatten()
            })
            .map(str::to_owned)
    }

    pub fn has(&self, arg: &str) -> bool {
        self.args.iter().any(|candidate| candidate == arg)
    }

    /// Os pedidos JSON-RPC que a sessão mandou ao `trama-remote`.
    pub fn requests(&self) -> Vec<Value> {
        fs::read_to_string(self.dir.join("stdin"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }
}

/// Os programas falsos numa pasta, com a pasta home "remota" ao lado.
pub struct Fakes {
    root: PathBuf,
}

impl Fakes {
    /// Grava os falsos em `root/bin` e a pasta home remota em `root/remote`.
    pub fn install(root: &Path) -> Self {
        let fakes = Self {
            root: root.to_path_buf(),
        };
        let bin = fakes.bin();
        for (name, text) in [
            ("ssh", SSH),
            ("docker", DOCKER),
            ("podman", DOCKER),
            ("devcontainer", DEVCONTAINER),
            ("ssh-agent", SSH_AGENT),
            ("ssh-add", SSH_ADD),
        ] {
            xprotect::known_executable(&bin.join(name), &format!("{RECORD}{text}"));
        }
        fs::create_dir_all(fakes.remote_home()).unwrap();
        fs::create_dir_all(bin.join("remote-bin")).unwrap();
        fs::write(
            bin.join("remote-home"),
            fakes.remote_home().display().to_string(),
        )
        .unwrap();
        fakes.set_host_key(HOST_KEY);
        fs::write(bin.join("container"), "app-1").unwrap();
        fakes
    }

    pub fn bin(&self) -> PathBuf {
        self.root.join("bin")
    }

    /// A pasta home do lado de lá.
    pub fn remote_home(&self) -> PathBuf {
        self.root.join("remote")
    }

    /// O `PATH` com os falsos na frente.
    pub fn path(&self) -> OsString {
        let mut path = self.bin().into_os_string();
        path.push(":");
        path.push(std::env::var_os("PATH").unwrap_or_default());
        path
    }

    /// A chave que o host mostra.
    pub fn set_host_key(&self, key: &str) {
        fs::write(self.bin().join("host-key"), key).unwrap();
    }

    /// Todo comando do lado de lá passa a imprimir linhas antes da saída dele, como um
    /// `~/.ssh/rc` ou um login que escreve no stdout.
    pub fn noisy(&self) {
        fs::write(self.bin().join("noisy"), "").unwrap();
    }

    /// A próxima resposta de uma sessão não chega: a sessão cai antes dela, como uma conexão que
    /// cai no meio de uma chamada.
    pub fn drop_session(&self) {
        fs::write(self.bin().join("drop-session"), "").unwrap();
    }

    /// Se a sessão já caiu desde o [`Fakes::drop_session`].
    pub fn session_dropped(&self) -> bool {
        !self.bin().join("drop-session").exists()
    }

    /// As conexões mestras caem: os processos delas acabam, como quando a rede cai.
    pub fn kill_masters(&self) {
        let masters = fs::read_to_string(self.bin().join("masters")).unwrap_or_default();
        for pid in masters.lines().filter(|pid| !pid.trim().is_empty()) {
            let _ = std::process::Command::new("kill").arg(pid.trim()).status();
        }
    }

    /// Quantas vezes as sessões receberam um pedido do método.
    pub fn received(&self, method: &str) -> usize {
        self.calls("ssh")
            .iter()
            .chain(&self.calls("docker"))
            .flat_map(Call::requests)
            .filter(|request| request["method"] == method)
            .count()
    }

    /// O shell de login do lado de lá passa a ser `shell`, como um que não existe.
    pub fn set_login_shell(&self, shell: &str) {
        fs::write(self.bin().join("remote-shell"), shell).unwrap();
    }

    /// O host passa a recusar a conexão.
    pub fn unreachable(&self) {
        fs::write(self.bin().join("unreachable"), "").unwrap();
    }

    /// A senha que o host aceita, pelo askpass.
    pub fn expect_password(&self, password: &str) {
        fs::write(self.bin().join("password-hex"), hex(password)).unwrap();
    }

    /// A chave privada que o host aceita, pelo agente.
    pub fn expect_private_key(&self, key: &str) {
        fs::write(self.bin().join("key-hex"), hex(key)).unwrap();
    }

    /// O nome do container que está rodando.
    pub fn set_container(&self, name: &str) {
        fs::write(self.bin().join("container"), name).unwrap();
    }

    /// A pasta do devcontainer que existe.
    pub fn set_devcontainer_folder(&self, folder: &str) {
        fs::write(self.bin().join("devcontainer-folder"), folder).unwrap();
    }

    /// O `uname` do lado de lá passa a dizer `text`.
    pub fn set_uname(&self, text: &str) {
        xprotect::known_executable(
            &self.bin().join("remote-bin").join("uname"),
            &format!("#!/bin/sh\necho '{text}'\n"),
        );
    }

    /// O `trama-remote` da versão já instalado do lado de lá: um symlink para `binary`.
    pub fn preinstall(&self, version: &str, binary: &Path) {
        let dir = self.remote_home().join(".trama-remote").join(version);
        fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink(binary, dir.join("trama-remote")).unwrap();
    }

    /// O binário instalado do lado de lá.
    pub fn installed(&self, version: &str) -> PathBuf {
        self.remote_home()
            .join(".trama-remote")
            .join(version)
            .join("trama-remote")
    }

    /// As chamadas a um programa, em ordem.
    pub fn calls(&self, program: &str) -> Vec<Call> {
        let mut calls = Vec::new();
        for n in 0.. {
            let dir = self.bin().join("calls").join(format!("{program}-{n}"));
            if !dir.is_dir() {
                break;
            }
            let read = |file: &str| fs::read_to_string(dir.join(file)).unwrap_or_default();
            calls.push(Call {
                program: program.to_owned(),
                args: read("args").lines().map(str::to_owned).collect(),
                cwd: PathBuf::from(read("cwd").trim()),
                env: read("env").lines().map(str::to_owned).collect(),
                dir,
            });
        }
        calls
    }

    /// Todos os arquivos que os falsos gravaram.
    pub fn recorded_text(&self) -> String {
        let mut text = String::new();
        let mut pending = vec![self.bin().join("calls")];
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                } else if let Ok(content) = fs::read(&path) {
                    text.push_str(&String::from_utf8_lossy(&content));
                }
            }
        }
        text
    }
}

impl Drop for Fakes {
    /// Mata as mestras em background que os testes deixaram, como o fim do `ControlPersist`.
    fn drop(&mut self) {
        let masters = fs::read_to_string(self.bin().join("masters")).unwrap_or_default();
        for pid in masters.lines().filter(|pid| !pid.trim().is_empty()) {
            let _ = std::process::Command::new("kill").arg(pid.trim()).status();
        }
    }
}

/// O texto em hexadecimal, como o `od -An -tx1` o mostra sem espaços.
pub fn hex(text: &str) -> String {
    text.bytes().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

/// A pasta com o `trama-remote` que o `cargo` compilou para os testes, ao lado do executável do
/// teste.
pub fn remote_binaries() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().and_then(Path::parent).unwrap().to_path_buf();
    assert!(
        dir.join("trama-remote").is_file(),
        "o trama-remote não está em {}: rode os testes com --workspace",
        dir.display()
    );
    dir
}
