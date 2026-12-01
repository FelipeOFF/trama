//! O CLI do Delta no sandbox do spike (L132): `sandbox-exec -p <perfil> <delta> --database-dir
//! <cópia> thread …`, sem escrita na pasta original, salvo `installation-locks/`, e sem rede
//! externa.

use std::fs;
use std::io;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use super::{CliOutput, DeltaCli, DeltaImportError};
use crate::CancellationToken;

/// O `sandbox-exec` do macOS.
pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";
/// A pasta da raiz real em que o `delta-app` headless abre o lock de instalação.
pub const INSTALLATION_LOCKS: &str = "installation-locks";
/// As variáveis do Delta que trocariam a pasta de dados ou a thread dos comandos.
const DELTA_VARS: [&str; 2] = ["DELTA_CLI_DATABASE_DIR", "DELTA_CURRENT_THREAD_ID"];
const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);

/// O perfil do spike, com os caminhos passados como parâmetros do sandbox.
pub const SANDBOX_PROFILE: &str = "(version 1)\n\
    (allow default)\n\
    (deny file-write* (subpath (param \"ROOT\")))\n\
    (allow file-write* (subpath (param \"LOCKS\")))\n\
    (deny network-outbound (remote ip))\n";

/// O CLI do Delta sobre a cópia, dentro do sandbox.
#[derive(Debug, Clone)]
pub struct SandboxedDelta {
    executable: PathBuf,
    copy_root: PathBuf,
    output_dir: PathBuf,
    real_root: String,
    cancel: CancellationToken,
}

impl SandboxedDelta {
    /// O CLI `executable` sobre a cópia em `copy_root`, protegendo `real_root`; as saídas de cada
    /// chamada ficam em `output_dir`.
    pub fn new(
        executable: &Path,
        copy_root: &Path,
        output_dir: &Path,
        real_root: &Path,
    ) -> Result<Self, DeltaImportError> {
        let root = real_root
            .to_str()
            .ok_or_else(|| DeltaImportError::NonUtf8 {
                path: real_root.to_path_buf(),
            })?;
        let lock_dir = real_root.join(INSTALLATION_LOCKS);
        if let Err(source) = validate_lock_dir(&lock_dir) {
            return Err(DeltaImportError::DataDir {
                path: lock_dir,
                source,
            });
        }
        Ok(Self {
            executable: executable.to_path_buf(),
            copy_root: copy_root.to_path_buf(),
            output_dir: output_dir.to_path_buf(),
            real_root: root.to_owned(),
            cancel: CancellationToken::new(),
        })
    }

    pub(super) fn with_cancellation(mut self, cancel: CancellationToken) -> Self {
        self.cancel = cancel;
        self
    }

    /// O comando de `args` (depois de `--database-dir <cópia>`), no sandbox.
    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(SANDBOX_EXEC);
        command
            .arg("-D")
            .arg(format!("ROOT={}", self.real_root))
            .arg("-D")
            .arg(format!(
                "LOCKS={}/{INSTALLATION_LOCKS}",
                self.real_root.trim_end_matches('/')
            ))
            .arg("-p")
            .arg(SANDBOX_PROFILE)
            .arg(&self.executable)
            .arg("--database-dir")
            .arg(&self.copy_root)
            .args(args)
            .stdin(Stdio::null())
            .process_group(0);
        for var in DELTA_VARS {
            command.env_remove(var);
        }
        command
    }

    fn spawn_error(&self, source: io::Error) -> DeltaImportError {
        DeltaImportError::Spawn {
            executable: self.executable.clone(),
            source,
        }
    }
    /// Limita a espera pelo CLI. Cada chamada tem arquivos próprios porque o `delta-app` pode
    /// manter a saída da chamada que o iniciou aberta e continuar escrevendo nela.
    pub fn run_with_timeout(
        &self,
        args: &[&str],
        timeout: Duration,
    ) -> Result<CliOutput, DeltaImportError> {
        if self.cancel.is_cancelled() {
            return Err(DeltaImportError::Cancelled);
        }
        let stderr =
            tempfile::tempfile_in(&self.output_dir).map_err(|error| self.spawn_error(error))?;
        let stdout =
            tempfile::tempfile_in(&self.output_dir).map_err(|error| self.spawn_error(error))?;
        let mut child = self
            .command(args)
            .stdout(
                stdout
                    .try_clone()
                    .map_err(|error| self.spawn_error(error))?,
            )
            .stderr(
                stderr
                    .try_clone()
                    .map_err(|error| self.spawn_error(error))?,
            )
            .spawn()
            .map_err(|error| self.spawn_error(error))?;
        let status = match wait_for(&mut child, timeout, &self.cancel) {
            Ok(status) => status,
            Err(error) => {
                if let Some(group) = i32::try_from(child.id())
                    .ok()
                    .and_then(rustix::process::Pid::from_raw)
                {
                    let _ =
                        rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
                }
                let _ = child.kill();
                let _ = wait_for(
                    &mut child,
                    super::processes::STOP_TIMEOUT,
                    &CancellationToken::new(),
                );
                if self.cancel.is_cancelled() {
                    return Err(DeltaImportError::Cancelled);
                }
                return Err(self.spawn_error(error));
            }
        };
        let out = read_output(&stdout).map_err(|error| self.spawn_error(error))?;
        Ok(if status.success() {
            CliOutput::Success(out)
        } else {
            let err = read_output(&stderr).map_err(|error| self.spawn_error(error))?;
            CliOutput::Failure(failure_message(&err, &out, status.code()))
        })
    }
}

impl DeltaCli for SandboxedDelta {
    fn run(&self, args: &[&str]) -> Result<CliOutput, DeltaImportError> {
        self.run_with_timeout(args, COMMAND_TIMEOUT)
    }
}

fn validate_lock_dir(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "installation-locks precisa ser um diretório sem link simbólico",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn wait_for(
    child: &mut Child,
    timeout: Duration,
    cancel: &CancellationToken,
) -> io::Result<ExitStatus> {
    let started = Instant::now();
    loop {
        if cancel.is_cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if started.elapsed() >= timeout {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "o CLI do Delta excedeu o tempo de espera",
            ));
        }
        std::thread::sleep(super::processes::POLL_INTERVAL);
    }
}

fn read_output(file: &fs::File) -> io::Result<String> {
    use std::os::unix::fs::FileExt as _;

    // Um processo que herdou a saída pode continuar escrevendo depois de o CLI sair.
    let len = usize::try_from(file.metadata()?.len()).map_err(io::Error::other)?;
    let mut bytes = vec![0; len];
    file.read_exact_at(&mut bytes, 0)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// A mensagem de uma chamada que falhou: o stderr, o stdout ou o código de saída.
fn failure_message(stderr: &str, stdout: &str, code: Option<i32>) -> String {
    [stderr, stdout]
        .into_iter()
        .map(str::trim)
        .find(|text| !text.is_empty())
        .map_or_else(
            || match code {
                Some(code) => format!("o CLI do Delta saiu com o código {code}"),
                None => "o CLI do Delta foi interrompido por um sinal".to_owned(),
            },
            str::to_owned,
        )
}
