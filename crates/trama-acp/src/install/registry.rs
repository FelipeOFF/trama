//! O registry público do ACP: de onde vem a versão do Claude Agent e como instalá-la (G05).

use std::collections::HashMap;
use std::path::{Component, Path};

use reqwest::StatusCode;
use reqwest::header::{ETAG, IF_NONE_MATCH};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{AGENT_ID, InstallError, NPM_PACKAGE, minimum_version};

/// A cópia guardada do registry, com o `ETag` da resposta que a trouxe.
#[derive(Debug, Serialize, Deserialize)]
struct Cached {
    etag: Option<String>,
    registry: Value,
}

/// O registry atual: pergunta com o `ETag` da cópia guardada e fica com ela no `304`. Sem resposta
/// do servidor, a cópia guardada vale.
pub async fn fetch(http: &reqwest::Client, url: &str, cache: &Path) -> Result<Value, InstallError> {
    let mut cached: Option<Cached> = std::fs::read(cache)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let mut request = http.get(url);
    if let Some(etag) = cached.as_ref().and_then(|cached| cached.etag.as_deref()) {
        request = request.header(IF_NONE_MATCH, etag);
    }
    let reason = match request.send().await {
        Ok(response) if response.status() == StatusCode::NOT_MODIFIED => match cached.take() {
            Some(cached) => return Ok(cached.registry),
            None => "HTTP 304 sem cópia guardada".to_owned(),
        },
        Ok(response) if response.status().is_success() => {
            let etag = response
                .headers()
                .get(ETAG)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let body = response.bytes().await.map_err(|error| error.to_string());
            match body.and_then(|body| {
                serde_json::from_slice::<Value>(&body).map_err(|error| error.to_string())
            }) {
                Ok(registry) => {
                    save(
                        cache,
                        &Cached {
                            etag,
                            registry: registry.clone(),
                        },
                    );
                    return Ok(registry);
                }
                Err(reason) => reason,
            }
        }
        Ok(response) => format!("HTTP {}", response.status().as_u16()),
        Err(error) => error.to_string(),
    };
    match cached {
        Some(cached) => {
            tracing::warn!("using the cached ACP registry: {reason}");
            Ok(cached.registry)
        }
        None => Err(InstallError::Registry {
            url: url.to_owned(),
            reason,
        }),
    }
}

fn save(path: &Path, cached: &Cached) {
    let written = serde_json::to_vec(cached)
        .map_err(std::io::Error::from)
        .and_then(|bytes| std::fs::write(path, bytes));
    if let Err(error) = written {
        tracing::warn!("could not cache the ACP registry: {error}");
    }
}

/// A versão do Claude Agent que o registry lista e como instalá-la nesta plataforma.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub(crate) version: semver::Version,
    pub(crate) source: Source,
}

/// De onde vem a versão: o binário de release da plataforma ou o pacote npm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Binary(BinaryRelease),
    /// O pacote com a versão, como `@agentclientprotocol/claude-agent-acp@0.107.0`.
    Npm {
        package: String,
    },
}

/// Um binário já validado contra a política do registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinaryRelease {
    pub(crate) archive: String,
    pub(crate) cmd: String,
    pub(crate) sha256: String,
    pub(crate) format: ArchiveFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    Zip,
    TarGz,
}

#[derive(Debug, Deserialize)]
struct Entry {
    version: String,
    #[serde(default)]
    distribution: Distributions,
}

#[derive(Debug, Default, Deserialize)]
struct Distributions {
    #[serde(default)]
    binary: HashMap<String, Binary>,
    #[serde(default)]
    npx: Option<Npx>,
}

#[derive(Debug, Deserialize)]
struct Binary {
    archive: String,
    cmd: String,
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct Npx {
    package: String,
}

/// A versão do Claude Agent no registry, conferida pela política: versão mínima, nome exato do
/// pacote npm e, para o binário, as releases do `claude-agent-acp`, `.tar.gz` ou `.zip`, SHA-256
/// em hex e comando relativo. O binário da plataforma vem antes do npm.
pub fn release(
    registry: &Value,
    platform: Option<&str>,
    releases: &str,
) -> Result<Release, InstallError> {
    let entry = registry["agents"]
        .as_array()
        .and_then(|agents| agents.iter().find(|agent| agent["id"] == AGENT_ID))
        .ok_or(InstallError::NotInRegistry)?;
    let entry: Entry =
        serde_json::from_value(entry.clone()).map_err(|error| InstallError::MalformedEntry {
            reason: error.to_string(),
        })?;
    let version =
        semver::Version::parse(&entry.version).map_err(|error| InstallError::MalformedEntry {
            reason: format!("a versão `{}` não é semver: {error}", entry.version),
        })?;
    if version < minimum_version() {
        return Err(InstallError::BelowMinimum {
            listed: entry.version,
        });
    }
    if let Some(npx) = &entry.distribution.npx {
        let (name, _) = split_package(&npx.package);
        if name != NPM_PACKAGE {
            return Err(InstallError::WrongPackage {
                package: name.to_owned(),
            });
        }
    }
    let source = match (
        platform.and_then(|key| entry.distribution.binary.get(key)),
        entry.distribution.npx,
    ) {
        (Some(binary), _) => check_binary(binary, releases)?,
        (None, Some(_)) => Source::Npm {
            package: format!("{NPM_PACKAGE}@{version}"),
        },
        (None, None) => {
            return Err(InstallError::NoDistribution {
                version: entry.version,
                platform: platform.map(str::to_owned),
            });
        }
    };
    Ok(Release { version, source })
}

fn check_binary(binary: &Binary, releases: &str) -> Result<Source, InstallError> {
    if !binary.archive.starts_with(releases) {
        return Err(InstallError::ForeignArchive {
            url: binary.archive.clone(),
            releases: releases.to_owned(),
        });
    }
    let format = if binary.archive.ends_with(".tar.gz") {
        ArchiveFormat::TarGz
    } else if Path::new(&binary.archive)
        .extension()
        .is_some_and(|extension| extension == "zip")
    {
        ArchiveFormat::Zip
    } else {
        return Err(InstallError::UnsupportedArchive {
            url: binary.archive.clone(),
        });
    };
    let is_hex = |c: char| c.is_ascii_digit() || ('a'..='f').contains(&c);
    if binary.sha256.len() != 64 || !binary.sha256.chars().all(is_hex) {
        return Err(InstallError::InvalidHash {
            sha256: binary.sha256.clone(),
        });
    }
    let relative = !binary.cmd.is_empty()
        && Path::new(&binary.cmd)
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
    if !relative {
        return Err(InstallError::NonRelativeCommand {
            cmd: binary.cmd.clone(),
        });
    }
    Ok(Source::Binary(BinaryRelease {
        archive: binary.archive.clone(),
        cmd: binary.cmd.clone(),
        sha256: binary.sha256.clone(),
        format,
    }))
}

/// O nome e a versão de `nome@versão`; o `@` do escopo não separa nada.
fn split_package(package: &str) -> (&str, Option<&str>) {
    match package.rfind('@') {
        Some(at) if at > 0 => (&package[..at], Some(&package[at + 1..])),
        _ => (package, None),
    }
}
