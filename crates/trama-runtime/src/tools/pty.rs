//! Um comando num PTY novo: o processo é o líder de uma sessão própria, com o PTY como terminal de
//! controle, e tudo o que ele escreve no terminal fica guardado na ordem em que chegou.
//!
//! Quando a chamada termina, por qualquer motivo, o grupo de processos do líder recebe `SIGKILL`, e
//! o que o comando deixou no fundo com `&` sai junto. Um processo que sai do grupo, num grupo
//! próprio (`set -m`) ou numa sessão nova (`setsid`), sobrevive à chamada: achar os processos da
//! sessão pediria código `unsafe`, que o workspace proíbe.

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::ExitStatus;
use std::time::Duration;

use pty_process::{Command, Pty};
use rustix::process::{Pid, Signal};
use rustix::termios::{OptionalActions, OutputModes};
use tokio::io::AsyncReadExt;
use tokio::process::Child;

/// Quanto a leitura espera o resto da saída depois que a sessão sai: um processo que fugiu da
/// sessão e ainda segura o terminal não prende a chamada.
const DRAIN: Duration = Duration::from_secs(2);

/// Quanto cada leitura do terminal pede.
const CHUNK: usize = 8192;

/// Um comando rodando num PTY.
pub struct Process {
    pty: Pty,
    child: Child,
    /// O grupo de processos do líder, morto quando a chamada termina.
    group: Option<Pid>,
    output: Vec<u8>,
}

impl Process {
    /// Roda `program` com `args` em `dir`, com estas variáveis como o ambiente inteiro: quem
    /// chama decide o que o comando herda do processo do Trama.
    pub fn spawn<A, K, V>(
        program: &OsStr,
        args: impl IntoIterator<Item = A>,
        dir: &Path,
        env: impl IntoIterator<Item = (K, V)>,
    ) -> io::Result<Self>
    where
        A: AsRef<OsStr>,
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        let (pty, pts) = pty_process::open().map_err(io::Error::other)?;
        // O terminal entrega cada `\n` como foi escrito: a troca por `\r\n` do PTY às vezes
        // repete o `\r` no macOS, quando a fila de saída enche.
        let mut modes = rustix::termios::tcgetattr(&pts)?;
        modes.output_modes.remove(OutputModes::ONLCR);
        rustix::termios::tcsetattr(&pts, OptionalActions::Now, &modes)?;
        let child = Command::new(program)
            .args(args)
            .current_dir(dir)
            .env_clear()
            .envs(env)
            .kill_on_drop(true)
            .spawn(pts)
            .map_err(io::Error::other)?;
        let group = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(Pid::from_raw);
        Ok(Self {
            pty,
            child,
            group,
            output: Vec::new(),
        })
    }

    /// Lê a saída até o líder sair e o terminal fechar, e devolve como ele saiu.
    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        let mut buffer = vec![0; CHUNK];
        let mut status = None;
        loop {
            tokio::select! {
                read = self.pty.read(&mut buffer) => match read {
                    // O fim do arquivo, ou `EIO`, quando ninguém mais segura o terminal.
                    Ok(0) | Err(_) => break,
                    Ok(read) => self.output.extend_from_slice(&buffer[..read]),
                },
                exited = self.child.wait(), if status.is_none() => {
                    status = Some(exited?);
                    self.kill();
                    break;
                }
            }
        }
        self.drain().await;
        match status {
            Some(status) => Ok(status),
            None => self.child.wait().await,
        }
    }

    /// O que o comando escreveu no terminal até aqui.
    pub fn output(&self) -> &[u8] {
        &self.output
    }

    /// Mata a sessão e lê o que ainda estava no terminal.
    pub async fn stop(&mut self) {
        self.kill();
        self.drain().await;
    }

    /// Lê o que sobrou no terminal, até ele fechar ou a paciência acabar.
    async fn drain(&mut self) {
        let mut buffer = vec![0; CHUNK];
        let _ = tokio::time::timeout(DRAIN, async {
            while let Ok(read @ 1..) = self.pty.read(&mut buffer).await {
                self.output.extend_from_slice(&buffer[..read]);
            }
        })
        .await;
    }

    fn kill(&self) {
        if let Some(group) = self.group {
            // O grupo pode já ter saído inteiro; não há o que matar.
            let _ = rustix::process::kill_process_group(group, Signal::KILL);
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.kill();
    }
}
