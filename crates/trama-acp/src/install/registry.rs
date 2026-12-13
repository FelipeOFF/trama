//! O registry público do ACP: de onde vem a versão de cada agente e como instalá-la (G05, L141).

use std::collections::HashMap;
use std::path::{Component, Path};

use reqwest::StatusCode;
use reqwest::header::{ETAG, IF_NONE_MATCH};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::allowlist::Policy;
use super::{InstallError, write_atomically};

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
            None => "HTTP 304 without a cached copy".to_owned(),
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
        .map_err(InstallError::io(path))
        .and_then(|bytes| write_atomically(path, &bytes));
    if let Err(error) = written {
        tracing::warn!("could not cache the ACP registry: {error}");
    }
}

/// A versão do agente que o registry lista e como instalá-la nesta plataforma.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub(crate) version: semver::Version,
    pub(crate) source: Source,
    /// Os argumentos com que o registry manda subir o agente, como o `--acp` do Gemini CLI.
    pub(crate) args: Vec<String>,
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
    pub(crate) archive: reqwest::Url,
    pub(crate) release_prefix: String,
    pub(crate) cmd: String,
    pub(crate) sha256: String,
    pub(crate) format: ArchiveFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    Zip,
    TarGz,
    /// The program itself, as Antigravity's `.exe` on Windows (#237), kept at the `cmd` path.
    Executable,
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
    #[serde(default)]
    args: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Npx {
    package: String,
    #[serde(default)]
    args: Vec<String>,
}

/// A versão do agente da política no registry, conferida por ela: versão mínima, nome exato do
/// pacote npm e, para o binário, as releases do agente num dos prefixos de `releases`, `.tar.gz`,
/// `.zip` ou `.exe` solto, SHA-256 em hex e comando relativo. O binário da plataforma vem antes do npm; uma distribuição
/// que a política não aceita, como o npm de um agente que só vem em binário, fica de fora.
pub fn release(
    registry: &Value,
    policy: &Policy,
    platform: Option<&str>,
    releases: &[String],
) -> Result<Release, InstallError> {
    let (id, agent) = (policy.id, policy.name);
    let entry = registry["agents"]
        .as_array()
        .and_then(|agents| agents.iter().find(|entry| entry["id"] == id))
        .ok_or(InstallError::NotInRegistry { id })?;
    let entry: Entry =
        serde_json::from_value(entry.clone()).map_err(|error| InstallError::MalformedEntry {
            id,
            reason: error.to_string(),
        })?;
    let version =
        semver::Version::parse(&entry.version).map_err(|error| InstallError::MalformedEntry {
            id,
            reason: format!("the version `{}` is not semver: {error}", entry.version),
        })?;
    if version < policy.minimum_version() {
        return Err(InstallError::BelowMinimum {
            agent,
            listed: entry.version,
            minimum: policy.minimum_version().to_string(),
        });
    }
    let npm = policy.npm_package.zip(entry.distribution.npx);
    if let Some((expected, npx)) = &npm {
        let (name, _) = split_package(&npx.package);
        if name != *expected {
            return Err(InstallError::WrongPackage {
                agent,
                expected,
                package: name.to_owned(),
            });
        }
    }
    let binary = Some(releases)
        .filter(|releases| !releases.is_empty())
        .zip(platform.and_then(|key| entry.distribution.binary.get(key)));
    let (source, args) = match (binary, npm) {
        (Some((releases, binary)), _) => {
            (check_binary(agent, binary, releases)?, binary.args.clone())
        }
        (None, Some((expected, npx))) => (
            Source::Npm {
                package: format!("{expected}@{version}"),
            },
            npx.args,
        ),
        (None, None) => {
            return Err(InstallError::NoDistribution {
                agent,
                version: entry.version,
                platform: platform.map(str::to_owned),
            });
        }
    };
    Ok(Release {
        version,
        source,
        args,
    })
}

fn check_binary(
    agent: &'static str,
    binary: &Binary,
    releases: &[String],
) -> Result<Source, InstallError> {
    let foreign = || InstallError::ForeignArchive {
        agent,
        url: binary.archive.clone(),
        releases: releases.join(" or "),
    };
    let archive = reqwest::Url::parse(&binary.archive).map_err(|_| foreign())?;
    let release_prefix = releases
        .iter()
        .find(|prefix| in_release_prefix(&archive, prefix))
        .ok_or_else(foreign)?
        .clone();
    let format = ArchiveFormat::from_path(archive.path()).ok_or_else(|| {
        InstallError::UnsupportedArchive {
            agent,
            url: binary.archive.clone(),
        }
    })?;
    let is_hex = |c: char| c.is_ascii_digit() || ('a'..='f').contains(&c);
    if binary.sha256.len() != 64 || !binary.sha256.chars().all(is_hex) {
        return Err(InstallError::InvalidHash {
            agent,
            sha256: binary.sha256.clone(),
        });
    }
    let relative = !binary.cmd.is_empty()
        && Path::new(&binary.cmd)
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
    if !relative {
        return Err(InstallError::NonRelativeCommand {
            agent,
            cmd: binary.cmd.clone(),
        });
    }
    Ok(Source::Binary(BinaryRelease {
        archive,
        release_prefix,
        cmd: binary.cmd.clone(),
        sha256: binary.sha256.clone(),
        format,
    }))
}

/// Checks the normalized URL and rejects separators that a server could decode differently.
pub(super) fn in_release_prefix(url: &reqwest::Url, prefix: &str) -> bool {
    let path = url.path().to_ascii_lowercase();
    url.as_str().starts_with(prefix)
        && ["%2f", "%5c", "%25"]
            .iter()
            .all(|part| !path.contains(part))
}

impl ArchiveFormat {
    fn from_path(path: &str) -> Option<Self> {
        if path.ends_with(".tar.gz") {
            return Some(Self::TarGz);
        }
        match Path::new(path).extension()?.to_str()? {
            "zip" => Some(Self::Zip),
            "exe" => Some(Self::Executable),
            _ => None,
        }
    }
}

/// O nome e a versão de `nome@versão`; o `@` do escopo não separa nada.
fn split_package(package: &str) -> (&str, Option<&str>) {
    match package.rfind('@') {
        Some(at) if at > 0 => (&package[..at], Some(&package[at + 1..])),
        _ => (package, None),
    }
}
