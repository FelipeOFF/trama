//! O SSH de um ambiente pelo `ssh` do sistema (R12, J07, J31): a conexão mestra, a autenticação
//! dela, as chamadas que passam por ela e a leitura da chave do host.
//!
//! Todo `ssh` roda na pasta dos ambientes da instância, e o socket da mestra e o `known_hosts`
//! vão pelo nome relativo a ela: o caminho do socket fica curto para o limite do macOS (104 bytes)
//! mesmo com um `TRAMA_HOME` longo, e o caminho do `known_hosts` não passa pela expansão de `%` e
//! de espaços do `ssh`.
//!
//! A mestra roda um comando que só espera a entrada fechar: a primeira linha que ele imprime diz
//! que a autenticação terminou. Com `connection_persist` diferente de `0`, o `ssh` a deixa em
//! background pelo `ControlPersist`, e ela fica viva para o próximo processo do Trama; com `0`, ela
//! é o próprio processo, e acaba quando a entrada fecha, junto com o processo do Trama.

use std::fmt::Write as _;
use std::process::Stdio;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};
use tokio::process::{Child, ChildStdout, Command};

use crate::error::Error;
use crate::host_key::{HostKey, KNOWN_HOSTS, alias};
use crate::shell;
use crate::transport::{Auth, SHOWN_ERROR, Target, Transport, private_dir};

/// A linha que a mestra imprime quando a autenticação termina.
const READY: &str = "trama-ready";

/// O comando da mestra: diz que está pronta e espera a entrada fechar.
const WATCHDOG: &str = "echo trama-ready && exec cat >/dev/null";

/// Em quantos segundos uma conexão com um host que não responde falha.
const CONNECT_TIMEOUT: u32 = 15;

/// De quantos em quantos segundos a mestra confere que o host ainda responde.
const ALIVE_INTERVAL: u32 = 15;

/// Quantas conferências sem resposta derrubam a mestra.
const ALIVE_COUNT: u32 = 3;

/// As variáveis de locale entre estas, que o `SendEnv LANG LC_*` dos `ssh_config` do sistema
/// mandaria.
fn locale_vars(names: impl Iterator<Item = std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    names
        .filter(|name| name == "LANG" || name.as_encoded_bytes().starts_with(b"LC_"))
        .collect()
}

/// A mestra que este processo abriu: o `ssh` com o comando que espera a entrada fechar.
#[derive(Debug)]
pub struct Master {
    child: Child,
}

/// O `ssh-agent` temporário com a chave própria do ambiente.
struct Agent {
    child: Child,
    /// O socket, relativo à pasta dos ambientes.
    socket: String,
    /// A saída do agente, que fica aberta enquanto ele vive.
    _stdout: BufReader<ChildStdout>,
}

impl Transport {
    /// O destino e quanto a mestra fica aberta.
    fn ssh_target(&self) -> (&str, &str) {
        match &self.settings.target {
            Target::Ssh {
                destination,
                persist,
            } => (destination, persist),
            _ => ("", ""),
        }
    }

    /// Um nome curto e fixo do ambiente, para os arquivos da pasta dos ambientes.
    fn short(&self) -> String {
        crate::install::local_sha256(self.settings.name.as_bytes())[..16].to_owned()
    }

    /// O socket da mestra, relativo à pasta dos ambientes.
    fn control_path(&self) -> String {
        format!("c-{}", self.short())
    }

    /// O `ssh` do sistema na pasta dos ambientes, sem `-F`, com o socket da mestra e o
    /// `known_hosts` da instância, com conferência estrita pelo apelido do ambiente. Um host que
    /// não responde falha a conexão depois de [`CONNECT_TIMEOUT`] segundos, e uma mestra que deixa
    /// de ouvir o host cai depois de [`ALIVE_INTERVAL`] vezes [`ALIVE_COUNT`] segundos, o que
    /// fecha as sessões dela e leva à reconexão (R20). As variáveis de locale do processo ficam
    /// de fora, para o `SendEnv` do `ssh_config` do sistema não as mandar ao remoto (J29).
    fn ssh(&self) -> Command {
        let mut command = self.program("ssh");
        for name in locale_vars(std::env::vars_os().map(|(name, _)| name)) {
            command.env_remove(name);
        }
        command.current_dir(&self.settings.state_dir).args([
            "-o".to_owned(),
            format!("ConnectTimeout={CONNECT_TIMEOUT}"),
            "-o".to_owned(),
            format!("ServerAliveInterval={ALIVE_INTERVAL}"),
            "-o".to_owned(),
            format!("ServerAliveCountMax={ALIVE_COUNT}"),
            "-o".to_owned(),
            format!("ControlPath={}", self.control_path()),
            "-o".to_owned(),
            format!("UserKnownHostsFile={KNOWN_HOSTS}"),
            "-o".to_owned(),
            "GlobalKnownHostsFile=/dev/null".to_owned(),
            "-o".to_owned(),
            "StrictHostKeyChecking=yes".to_owned(),
            "-o".to_owned(),
            format!("HostKeyAlias={}", alias(&self.settings.name)),
            "-o".to_owned(),
            "UpdateHostKeys=no".to_owned(),
        ]);
        command
    }

    /// O `ssh` de uma chamada que passa pela mestra e nunca pede senha.
    pub fn ssh_client(&self) -> Command {
        let mut command = self.ssh();
        command.args(["-o", "ControlMaster=no", "-o", "BatchMode=yes", "-T"]);
        command
    }

    /// O bloco `Host` de um `ssh_config` que alcança o ambiente pela mestra aberta, com o apelido
    /// `host`: o socket da mestra e o `known_hosts` da instância em caminho absoluto, a mesma
    /// conferência estrita da chave do host e o `BatchMode`, para uma chamada sem mestra falhar em
    /// vez de pedir senha. Não leva senha nem chave. `None` num ambiente que não é SSH.
    pub fn ssh_config_host(&self, host: &str) -> Option<String> {
        let Target::Ssh { destination, .. } = &self.settings.target else {
            return None;
        };
        let (user, hostname) = match destination.rsplit_once('@') {
            Some((user, hostname)) => (Some(user), hostname),
            None => (None, destination.as_str()),
        };
        let quoted = |name: &str| {
            let path = self.settings.state_dir.join(name).display().to_string();
            format!("\"{}\"", path.replace('%', "%%"))
        };
        let mut block = format!("Host {host}\n  HostName {hostname}\n");
        if let Some(user) = user {
            let _ = writeln!(block, "  User {user}");
        }
        let _ = write!(
            block,
            "  ControlMaster no\n  ControlPath {}\n  UserKnownHostsFile {}\n  \
             GlobalKnownHostsFile /dev/null\n  StrictHostKeyChecking yes\n  HostKeyAlias {}\n  \
             UpdateHostKeys no\n  BatchMode yes\n",
            quoted(&self.control_path()),
            quoted(KNOWN_HOSTS),
            alias(&self.settings.name),
        );
        Some(block)
    }

    /// Se há conexão mestra viva: `None` num ambiente que não é SSH.
    pub async fn is_connected(&self) -> Option<bool> {
        match &self.settings.target {
            Target::Ssh { .. } => Some(self.check().await),
            Target::Docker { .. } | Target::Devcontainer { .. } => None,
        }
    }

    /// O `ssh -O check` da mestra.
    async fn check(&self) -> bool {
        if !self.settings.state_dir.join(self.control_path()).exists() {
            return false;
        }
        let mut command = self.ssh();
        command.args(["-O", "check"]).arg(self.ssh_target().0);
        self.output(&mut command, None)
            .await
            .is_ok_and(|output| output.status.success())
    }

    /// Manda a mestra sair e diz se havia uma. Num ambiente que não é SSH, não há o que fechar.
    pub async fn disconnect(&self) -> Result<bool, Error> {
        if !matches!(self.settings.target, Target::Ssh { .. }) {
            return Ok(false);
        }
        let ours = self.master.lock().await.take();
        let exited = if self.settings.state_dir.join(self.control_path()).exists() {
            let mut command = self.ssh();
            command.args(["-O", "exit"]).arg(self.ssh_target().0);
            self.output(&mut command, None).await?.status.success()
        } else {
            false
        };
        let killed = match ours {
            Some(mut master) => {
                let _ = master.child.kill().await;
                true
            }
            None => false,
        };
        Ok(exited || killed)
    }

    /// A mestra viva deste processo ou de outro, ou uma nova. Sem chave do host aceita, nada
    /// conecta.
    pub async fn ensure_master(&self) -> Result<(), Error> {
        if self.settings.host_key.is_none() {
            return Err(Error::HostKeyNotAccepted {
                name: self.settings.name.clone(),
            });
        }
        let mut master = self.master.lock().await;
        if let Some(open) = master.as_mut() {
            // A mestra que este processo abriu vive enquanto o `ssh` dela vive.
            if matches!(open.child.try_wait(), Ok(None)) {
                return Ok(());
            }
            *master = None;
        }
        if self.check().await {
            return Ok(());
        }
        private_dir(&self.settings.state_dir).map_err(|source| Error::State {
            path: self.settings.state_dir.clone(),
            source,
        })?;
        // Um socket que o `-O check` não alcança ficou de uma mestra que morreu.
        let _ = std::fs::remove_file(self.settings.state_dir.join(self.control_path()));
        *master = Some(self.open_master().await?);
        drop(master);
        Ok(())
    }

    /// Abre a mestra com a autenticação do ambiente e espera ela dizer que está pronta.
    async fn open_master(&self) -> Result<Master, Error> {
        let (destination, persist) = self.ssh_target();
        let persist = if persist.trim() == "0" { "no" } else { persist };
        let mut command = self.ssh();
        command
            .args(["-o", "ControlMaster=yes", "-o"])
            .arg(format!("ControlPersist={persist}"))
            .arg("-T")
            .arg(destination)
            .arg(shell::posix(WATCHDOG));
        let agent = self.authenticate(&mut command).await?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let started = self.start_master(&mut command).await;
        if let Some(agent) = agent {
            self.stop_agent(agent).await;
        }
        let (mut child, stderr, ready) = started?;
        if ready {
            return Ok(Master { child });
        }
        let status = child.wait().await.map_err(|source| Error::Spawn {
            name: self.settings.name.clone(),
            program: "ssh".to_owned(),
            source,
        })?;
        let stderr = stderr.await.unwrap_or_default();
        Err(self.master_failed(status, &stderr))
    }

    /// Põe no comando da mestra a autenticação do ambiente: o askpass da senha, ou o agente
    /// temporário com a chave própria, que volta para ser encerrado.
    async fn authenticate(&self, command: &mut Command) -> Result<Option<Agent>, Error> {
        match &self.settings.auth {
            Auth::Default => Ok(None),
            Auth::Password { askpass, env } => {
                command
                    .env("SSH_ASKPASS", askpass)
                    .env("SSH_ASKPASS_REQUIRE", "force")
                    .envs(env.iter().map(|(name, value)| (name, value)));
                Ok(None)
            }
            Auth::PrivateKey { key } => {
                let agent = self.start_agent(key).await?;
                command.env("SSH_AUTH_SOCK", &agent.socket);
                Ok(Some(agent))
            }
        }
    }

    /// Sobe a mestra e espera a linha de pronto, com o stderr lido até o fim.
    async fn start_master(
        &self,
        command: &mut Command,
    ) -> Result<(Child, tokio::task::JoinHandle<Vec<u8>>, bool), Error> {
        let mut child = self.start(command)?;
        let stderr = tokio::spawn(read_all(child.stderr.take()));
        let ready = match child.stdout.take() {
            Some(stdout) => wait_ready(stdout).await,
            None => false,
        };
        Ok((child, stderr, ready))
    }

    /// O erro de uma mestra que saiu sem ficar pronta: a chave do host que não confere, ou o que
    /// o `ssh` disse.
    fn master_failed(&self, status: std::process::ExitStatus, stderr: &[u8]) -> Error {
        let text = String::from_utf8_lossy(stderr);
        if text.contains("Host key verification failed")
            || text.contains("REMOTE HOST IDENTIFICATION HAS CHANGED")
        {
            return Error::HostKeyChanged {
                name: self.settings.name.clone(),
            };
        }
        self.failed("a conexão SSH", status, stderr)
    }

    /// Sobe um `ssh-agent` temporário na pasta dos ambientes e carrega a chave pela entrada do
    /// `ssh-add`, sem gravá-la em arquivo.
    async fn start_agent(&self, key: &str) -> Result<Agent, Error> {
        let socket = format!("a-{}-{}", self.short(), std::process::id());
        let dir = &self.settings.state_dir;
        private_dir(dir).map_err(|source| Error::State {
            path: dir.clone(),
            source,
        })?;
        let _ = std::fs::remove_file(dir.join(&socket));
        let mut command = self.program("ssh-agent");
        command
            .current_dir(dir)
            .args(["-D", "-a", &socket])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = self.start(&mut command)?;
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill().await;
            return Err(self.agent_failed("o ssh-agent não abriu a saída"));
        };
        let mut stdout = BufReader::new(stdout);
        let mut line = String::new();
        // O agente em primeiro plano imprime o `SSH_AUTH_SOCK` quando o socket já existe.
        if stdout.read_line(&mut line).await.unwrap_or(0) == 0 {
            let _ = child.kill().await;
            return Err(self.agent_failed("o ssh-agent saiu sem abrir o socket"));
        }
        let agent = Agent {
            child,
            socket,
            _stdout: stdout,
        };
        let mut add = self.program("ssh-add");
        add.current_dir(dir)
            .env("SSH_AUTH_SOCK", &agent.socket)
            .arg("-");
        let added = match self.output(&mut add, Some(key.as_bytes().to_vec())).await {
            Ok(output) => self.succeeded("o ssh-add da chave própria", &output),
            Err(error) => Err(error),
        };
        if let Err(error) = added {
            self.stop_agent(agent).await;
            return Err(error);
        }
        Ok(agent)
    }

    fn agent_failed(&self, detail: &str) -> Error {
        Error::Failed {
            name: self.settings.name.clone(),
            what: "o ssh-agent temporário".to_owned(),
            detail: detail.to_owned(),
        }
    }

    async fn stop_agent(&self, mut agent: Agent) {
        let _ = agent.child.kill().await;
        let _ = std::fs::remove_file(self.settings.state_dir.join(&agent.socket));
    }

    /// A chave que o host mostra, lida numa conexão nova, fora da mestra e sem autenticação, pelo
    /// `ssh` do sistema com o `~/.ssh/config` da pessoa (para valer o `ProxyJump`), e nunca pelo
    /// `ssh-keyscan`. A chave não é aceita aqui.
    pub async fn scan_host_key(&self) -> Result<HostKey, Error> {
        let Target::Ssh { destination, .. } = &self.settings.target else {
            return Err(Error::NoHostKey {
                name: self.settings.name.clone(),
                detail: "só um ambiente ssh tem chave do host".to_owned(),
            });
        };
        let dir = &self.settings.state_dir;
        private_dir(dir).map_err(|source| Error::State {
            path: dir.clone(),
            source,
        })?;
        let scanned = format!("scan-{}-{}", self.short(), std::process::id());
        let _ = std::fs::remove_file(dir.join(&scanned));
        let mut command = self.program("ssh");
        command.current_dir(dir).args([
            "-o".to_owned(),
            "ControlMaster=no".to_owned(),
            "-o".to_owned(),
            "ControlPath=none".to_owned(),
            "-o".to_owned(),
            format!("UserKnownHostsFile={scanned}"),
            "-o".to_owned(),
            "GlobalKnownHostsFile=/dev/null".to_owned(),
            "-o".to_owned(),
            "StrictHostKeyChecking=accept-new".to_owned(),
            "-o".to_owned(),
            format!("HostKeyAlias={}", alias(&self.settings.name)),
            "-o".to_owned(),
            "HashKnownHosts=no".to_owned(),
            "-o".to_owned(),
            "UpdateHostKeys=no".to_owned(),
            "-o".to_owned(),
            "PreferredAuthentications=none".to_owned(),
            "-o".to_owned(),
            "BatchMode=yes".to_owned(),
            "-T".to_owned(),
            destination.clone(),
            "true".to_owned(),
        ]);
        let output = self.output(&mut command, None).await?;
        let file = dir.join(&scanned);
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let _ = std::fs::remove_file(&file);
        text.lines().find_map(HostKey::from_line).ok_or_else(|| {
            let shown = String::from_utf8_lossy(&output.stderr);
            Error::NoHostKey {
                name: self.settings.name.clone(),
                detail: if shown.trim().is_empty() {
                    "a conexão terminou sem a chave".to_owned()
                } else {
                    shown.trim().chars().take(SHOWN_ERROR).collect()
                },
            }
        })
    }
}

/// Lê a saída até a linha de pronto; `false` se ela fechar antes. O resto da saída continua sendo
/// lido, para nada do lado de lá bater num pipe fechado.
async fn wait_ready(stdout: ChildStdout) -> bool {
    let mut lines = BufReader::new(stdout).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if line.trim() == READY {
            tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
            return true;
        }
    }
    false
}

/// Tudo o que o pipe der, até fechar.
async fn read_all(pipe: Option<impl AsyncRead + Unpin>) -> Vec<u8> {
    let mut read = Vec::new();
    if let Some(mut pipe) = pipe {
        let _ = pipe.read_to_end(&mut read).await;
    }
    read
}

#[cfg(test)]
mod tests {
    use super::locale_vars;

    #[test]
    fn only_the_locale_variables_are_left_out_of_the_ssh_environment() {
        let names = [
            "LANG",
            "LC_ALL",
            "LC_CTYPE",
            "PATH",
            "HOME",
            "SSH_AUTH_SOCK",
            "CLANG",
        ]
        .map(std::ffi::OsString::from);

        assert_eq!(
            locale_vars(names.into_iter()),
            ["LANG", "LC_ALL", "LC_CTYPE"].map(std::ffi::OsString::from)
        );
    }
}
