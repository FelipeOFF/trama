//! O CLI do Delta no sandbox do spike (L132): `sandbox-exec -p <perfil> <delta> --database-dir
//! <cópia> thread …`, sem escrita na pasta original, salvo `installation-locks/`, e sem rede
//! externa.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::{CliOutput, DeltaCli, DeltaImportError};

/// O `sandbox-exec` do macOS.
pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";
/// A pasta da raiz real em que o `delta-app` headless abre o lock de instalação.
pub const INSTALLATION_LOCKS: &str = "installation-locks";
/// As variáveis do Delta que trocariam a pasta de dados ou a thread dos comandos.
const DELTA_VARS: [&str; 2] = ["DELTA_CLI_DATABASE_DIR", "DELTA_CURRENT_THREAD_ID"];

/// O perfil do sandbox para a pasta de dados `real_root`: tudo liberado, menos escrever nela,
/// salvo em `installation-locks/`, e abrir conexão de rede para fora da máquina.
pub fn sandbox_profile(real_root: &str) -> String {
    let root = quoted(real_root);
    let locks = quoted(&format!("{real_root}/{INSTALLATION_LOCKS}"));
    format!(
        "(version 1)\n\
         (allow default)\n\
         (deny file-write* (subpath {root}))\n\
         (allow file-write* (subpath {locks}))\n\
         (deny network-outbound (remote ip))\n"
    )
}

/// O texto como string do perfil, com as aspas e as barras escapadas.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// O CLI do Delta sobre a cópia, dentro do sandbox.
#[derive(Debug, Clone)]
pub struct SandboxedDelta {
    executable: PathBuf,
    copy_root: PathBuf,
    output_dir: PathBuf,
    profile: String,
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
        Ok(Self {
            executable: executable.to_path_buf(),
            copy_root: copy_root.to_path_buf(),
            output_dir: output_dir.to_path_buf(),
            profile: sandbox_profile(root),
        })
    }

    /// O comando de `args` (depois de `--database-dir <cópia>`), no sandbox.
    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(SANDBOX_EXEC);
        command
            .arg("-p")
            .arg(&self.profile)
            .arg(&self.executable)
            .arg("--database-dir")
            .arg(&self.copy_root)
            .args(args)
            .stdin(Stdio::null());
        for var in DELTA_VARS {
            command.env_remove(var);
        }
        command
    }

    fn spawn_error(&self, source: std::io::Error) -> DeltaImportError {
        DeltaImportError::Spawn {
            executable: self.executable.clone(),
            source,
        }
    }
}

impl DeltaCli for SandboxedDelta {
    /// Roda o comando com a saída em arquivos, e não em pipes: o `delta-app` que o CLI sobe pode
    /// herdar os descritores e seguir vivo depois que o CLI sai.
    fn run(&self, args: &[&str]) -> Result<CliOutput, DeltaImportError> {
        let stdout_path = self.output_dir.join("stdout");
        let stderr_path = self.output_dir.join("stderr");
        let stdout = File::create(&stdout_path).map_err(|error| self.spawn_error(error))?;
        let stderr = File::create(&stderr_path).map_err(|error| self.spawn_error(error))?;
        let status = self
            .command(args)
            .stdout(stdout)
            .stderr(stderr)
            .status()
            .map_err(|error| self.spawn_error(error))?;
        let read = |path: &Path| {
            fs::read(path)
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .map_err(|error| self.spawn_error(error))
        };
        let out = read(&stdout_path)?;
        Ok(if status.success() {
            CliOutput::Success(out)
        } else {
            let err = read(&stderr_path)?;
            CliOutput::Failure(failure_message(&err, &out, status.code()))
        })
    }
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
