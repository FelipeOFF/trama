//! O binário de release: baixa o arquivo, confere o SHA-256 do registry e abre no diretório da
//! instalação (G05).

use std::fmt::Write as _;
use std::fs::File;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use super::InstallError;
use super::registry::{ArchiveFormat, BinaryRelease, in_release_prefix};

/// O nome do arquivo baixado dentro do diretório da instalação, apagado depois de aberto.
const DOWNLOAD: &str = ".download";

/// Instala o binário em `dir` e devolve o caminho do comando.
pub async fn install(
    agent: &'static str,
    release: &BinaryRelease,
    dir: &Path,
) -> Result<PathBuf, InstallError> {
    let download = dir.join(DOWNLOAD);
    let got = fetch(agent, release, &download).await?;
    if got != release.sha256 {
        let _ = std::fs::remove_file(&download);
        return Err(InstallError::HashMismatch {
            agent,
            expected: release.sha256.clone(),
            got,
        });
    }
    let format = release.format;
    let program = dir.join(
        Path::new(&release.cmd)
            .components()
            .filter(|part| *part != Component::CurDir)
            .collect::<PathBuf>(),
    );
    if format == ArchiveFormat::Executable {
        place_executable(&download, &program)?;
    } else {
        let target = dir.to_path_buf();
        tokio::task::spawn_blocking(move || unpack(agent, &download, &target, format))
            .await
            .map_err(|error| InstallError::Archive {
                agent,
                reason: error.to_string(),
            })??;
    }
    if !program.is_file() {
        return Err(InstallError::MissingCommand {
            agent,
            cmd: release.cmd.clone(),
        });
    }
    Ok(program)
}

/// GitHub serves release files through its signed asset CDN. Other archives stay in their prefix.
fn download_redirects(prefix: String) -> reqwest::redirect::Policy {
    let github = prefix.starts_with("https://github.com/");
    reqwest::redirect::Policy::custom(move |attempt| {
        let url = attempt.url();
        let allowed = in_release_prefix(url, &prefix)
            || (github && in_release_prefix(url, "https://release-assets.githubusercontent.com/"));
        if allowed && attempt.previous().len() < 10 {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}

/// Baixa o arquivo para `path` e devolve o SHA-256 do que chegou, em hex minúsculo.
async fn fetch(
    agent: &'static str,
    release: &BinaryRelease,
    path: &Path,
) -> Result<String, InstallError> {
    let failed = |reason: String| InstallError::Download {
        agent,
        url: release.archive.to_string(),
        reason,
    };
    let http = super::http_builder()
        .redirect(download_redirects(release.release_prefix.clone()))
        .build()
        .map_err(|error| failed(error.to_string()))?;
    let mut response = http
        .get(release.archive.clone())
        .send()
        .await
        .map_err(|error| failed(error.to_string()))?;
    if !response.status().is_success() {
        return Err(failed(format!("HTTP {}", response.status().as_u16())));
    }
    let mut file = tokio::fs::File::create(path)
        .await
        .map_err(InstallError::io(path))?;
    let mut hash = Sha256::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| failed(error.to_string()))?
    {
        hash.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(InstallError::io(path))?;
    }
    file.flush().await.map_err(InstallError::io(path))?;
    let mut digest = String::new();
    for byte in hash.finalize() {
        write!(digest, "{byte:02x}")
            .map_err(std::io::Error::other)
            .map_err(InstallError::io(path))?;
    }
    Ok(digest)
}

/// Abre o `.zip` ou o `.tar.gz` em `dir`, com as permissões de cada arquivo, e apaga o baixado.
fn unpack(
    agent: &'static str,
    download: &Path,
    dir: &Path,
    format: ArchiveFormat,
) -> Result<(), InstallError> {
    let archive = |reason: String| InstallError::Archive { agent, reason };
    let file = File::open(download).map_err(InstallError::io(download))?;
    match format {
        ArchiveFormat::Executable => {}
        ArchiveFormat::Zip => zip::ZipArchive::new(file)
            .and_then(|mut zip| zip.extract(dir))
            .map_err(|error| archive(error.to_string()))?,
        ArchiveFormat::TarGz => {
            let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
            tar.set_preserve_permissions(true);
            tar.unpack(dir)
                .map_err(|error| archive(error.to_string()))?;
        }
    }
    std::fs::remove_file(download).map_err(InstallError::io(download))
}

/// Moves the downloaded program to `program` and lets it run.
fn place_executable(download: &Path, program: &Path) -> Result<(), InstallError> {
    if let Some(parent) = program.parent() {
        std::fs::create_dir_all(parent).map_err(InstallError::io(parent))?;
    }
    std::fs::rename(download, program).map_err(InstallError::io(program))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(program, std::fs::Permissions::from_mode(0o755))
            .map_err(InstallError::io(program))?;
    }
    Ok(())
}
