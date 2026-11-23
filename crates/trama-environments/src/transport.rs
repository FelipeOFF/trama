//! O transporte até um ambiente: o que roda um script POSIX do lado de lá, abre a sessão com o
//! `trama-remote` e, num container, copia o binário.

use std::ffi::OsString;
use std::fmt;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use crate::error::Error;
use crate::host_key::HostKey;
use crate::{program, shell, ssh};

/// Quanto do stderr de um comando que falhou entra na mensagem.
pub const SHOWN_ERROR: usize = 600;

/// Onde o ambiente fica e por onde o Trama chega a ele.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Um destino do `ssh` do sistema, com quanto a conexão mestra fica aberta depois do último
    /// uso (`connection_persist`): `0` a fecha junto com o processo do Trama.
    Ssh {
        destination: String,
        persist: String,
    },
    /// Um container que já está rodando, pela CLI compatível com o Docker.
    Docker { command: String, container: String },
    /// A pasta de um devcontainer, pelo `devcontainer exec`.
    Devcontainer { folder: String },
}

/// Como a conexão mestra de um ambiente SSH se autentica. Sem credencial guardada, valem o
/// `ssh-agent` e o `~/.ssh/config` da pessoa.
#[derive(Clone)]
pub enum Auth {
    /// O `ssh-agent` e o `~/.ssh/config` da pessoa.
    Default,
    /// A senha, que o `ssh` pede ao `askpass`: o próprio binário do Trama, com estas variáveis,
    /// que a lê das credenciais cifradas (J07).
    Password {
        askpass: PathBuf,
        env: Vec<(OsString, OsString)>,
    },
    /// A chave privada própria do ambiente, carregada num `ssh-agent` temporário pela entrada do
    /// `ssh-add` (R12).
    PrivateKey { key: String },
}

impl fmt::Debug for Auth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A chave é um segredo; as variáveis do askpass só dizem onde lê-lo.
        match self {
            Self::Default => f.write_str("Default"),
            Self::Password { askpass, env } => f
                .debug_struct("Password")
                .field("askpass", askpass)
                .field("env", env)
                .finish(),
            Self::PrivateKey { .. } => f.write_str("PrivateKey(..)"),
        }
    }
}

/// Os prazos do `ssh` de um ambiente (`environments.<nome>.connect_timeout` e
/// `environments.<nome>.keepalive_interval`). O padrão é o das settings: 15 s e 15 s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SshTiming {
    /// Em quanto tempo uma conexão com um host que não responde falha.
    pub connect_timeout: Duration,
    /// De quanto em quanto tempo a mestra confere que o host ainda responde; três conferências sem
    /// resposta a derrubam.
    pub keepalive_interval: Duration,
}

impl Default for SshTiming {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(15),
            keepalive_interval: Duration::from_secs(15),
        }
    }
}

/// O que o transporte de um ambiente precisa.
#[derive(Debug, Clone)]
pub struct TransportSettings {
    /// O nome do ambiente, o de `environments.<nome>`.
    pub name: String,
    pub target: Target,
    /// A pasta `0700` da instância com os sockets das conexões mestras e o `known_hosts`.
    pub state_dir: PathBuf,
    /// O `PATH` onde o `ssh`, o `ssh-agent`, o `ssh-add`, a CLI do Docker e o `devcontainer` são
    /// procurados; sem ele, o do processo.
    pub search_path: Option<OsString>,
    pub auth: Auth,
    /// A chave do host aceita no `trama env test`.
    pub host_key: Option<HostKey>,
    /// Os prazos do `ssh`, num ambiente SSH.
    pub timing: SshTiming,
}

/// O transporte até um ambiente. Num ambiente SSH, guarda a conexão mestra que este processo abriu.
#[derive(Debug)]
pub struct Transport {
    pub settings: TransportSettings,
    pub master: Mutex<Option<ssh::Master>>,
}

impl Transport {
    /// O transporte, com o destino, o container e a pasta conferidos: nenhum pode começar por `-`,
    /// para não virar uma opção do programa.
    pub fn new(settings: TransportSettings) -> Result<Self, Error> {
        let (field, value) = match &settings.target {
            Target::Ssh { destination, .. } => ("o destino", destination),
            Target::Docker { container, .. } => ("o container", container),
            Target::Devcontainer { folder } => ("a pasta do devcontainer", folder),
        };
        if value.trim().is_empty() || value.starts_with('-') {
            return Err(Error::InvalidTarget {
                name: settings.name,
                reason: format!("{field} `{value}` está vazio ou começa por `-`"),
            });
        }
        Ok(Self {
            settings,
            master: Mutex::new(None),
        })
    }

    /// O nome do ambiente.
    pub fn name(&self) -> &str {
        &self.settings.name
    }

    pub const fn target(&self) -> &Target {
        &self.settings.target
    }

    /// Abre a conexão: num ambiente SSH, reaproveita a conexão mestra viva ou abre uma, com a
    /// autenticação; num container, nada.
    pub async fn connect(&self) -> Result<(), Error> {
        match &self.settings.target {
            Target::Ssh { .. } => self.ensure_master().await,
            Target::Docker { .. } | Target::Devcontainer { .. } => Ok(()),
        }
    }

    /// Roda o script POSIX do lado de lá, com `input` na entrada, e devolve a saída; um script
    /// que sai com outro código é um erro com o stderr dele.
    pub async fn run(
        &self,
        what: &str,
        script: &str,
        input: Option<Vec<u8>>,
    ) -> Result<String, Error> {
        self.connect().await?;
        let mut command = self.command(script);
        let ran = self.output(&mut command, input).await?;
        self.succeeded(what, &ran)?;
        Ok(String::from_utf8_lossy(&ran.stdout).into_owned())
    }

    /// Sobe o script do lado de lá com a entrada e a saída ligadas ao processo devolvido, como a
    /// sessão com o `trama-remote`.
    pub async fn spawn(&self, script: &str) -> Result<Child, Error> {
        self.connect().await?;
        let mut command = self.command(script);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        self.start(&mut command)
    }

    /// Copia o arquivo local para o caminho do container pelo `<docker_command> cp`.
    pub async fn copy(&self, local: &Path, remote: &str) -> Result<(), Error> {
        let Target::Docker { command, container } = &self.settings.target else {
            return Ok(());
        };
        let mut copy = self.program(command);
        copy.arg("cp")
            .arg(local)
            .arg(format!("{container}:{remote}"));
        let ran = self.output(&mut copy, None).await?;
        self.succeeded("a cópia do trama-remote", &ran)
    }

    /// O comando que roda o script do lado de lá, sem nada do ambiente local: no SSH, por cima da
    /// conexão mestra; num container, pelo `exec -i`.
    fn command(&self, script: &str) -> Command {
        match &self.settings.target {
            Target::Ssh { destination, .. } => {
                let mut command = self.ssh_client();
                command.arg(destination).arg(shell::posix(script));
                command
            }
            Target::Docker { command, container } => {
                let mut exec = self.program(command);
                exec.args(["exec", "-i", container, "sh", "-c", script]);
                exec
            }
            Target::Devcontainer { folder } => {
                let mut exec = self.program("devcontainer");
                exec.args(["exec", "--workspace-folder", folder, "sh", "-c", script]);
                exec
            }
        }
    }

    /// O programa, achado no `PATH` do transporte.
    pub fn program(&self, name: &str) -> Command {
        Command::new(program::resolve(name, self.settings.search_path.as_deref()))
    }

    pub fn start(&self, command: &mut Command) -> Result<Child, Error> {
        command.spawn().map_err(|source| Error::Spawn {
            name: self.settings.name.clone(),
            program: command
                .as_std()
                .get_program()
                .to_string_lossy()
                .into_owned(),
            source,
        })
    }

    /// Roda o comando até o fim, com `input` na entrada.
    pub async fn output(
        &self,
        command: &mut Command,
        input: Option<Vec<u8>>,
    ) -> Result<std::process::Output, Error> {
        command
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = self.start(command)?;
        let writer = child.stdin.take().zip(input).map(|(mut stdin, input)| {
            tokio::spawn(async move {
                // Quem fecha a entrada cedo responde pelo código de saída.
                let _ = stdin.write_all(&input).await;
            })
        });
        let output = child
            .wait_with_output()
            .await
            .map_err(|source| Error::Spawn {
                name: self.settings.name.clone(),
                program: command
                    .as_std()
                    .get_program()
                    .to_string_lossy()
                    .into_owned(),
                source,
            })?;
        if let Some(writer) = writer {
            let _ = writer.await;
        }
        Ok(output)
    }

    pub fn succeeded(&self, what: &str, output: &std::process::Output) -> Result<(), Error> {
        if output.status.success() {
            return Ok(());
        }
        Err(self.failed(what, output.status, &output.stderr))
    }

    pub fn failed(&self, what: &str, status: ExitStatus, stderr: &[u8]) -> Error {
        let shown = String::from_utf8_lossy(stderr);
        let shown: String = shown.trim().chars().take(SHOWN_ERROR).collect();
        let exit = status.code().map_or_else(
            || "foi interrompido".to_owned(),
            |code| format!("saiu com {code}"),
        );
        Error::Failed {
            name: self.settings.name.clone(),
            what: what.to_owned(),
            detail: if shown.is_empty() {
                exit
            } else {
                format!("{exit}: {shown}")
            },
        }
    }
}

/// Cria a pasta com permissão `0700`, ou a deixa com ela.
pub fn private_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}
