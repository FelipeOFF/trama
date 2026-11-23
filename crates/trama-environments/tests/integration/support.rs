//! Um ambiente de teste: a pasta da instância, os falsos e os transportes até eles.

use std::path::PathBuf;

use tempfile::TempDir;
use trama_environments::{
    Auth, HostKey, SshTiming, Target, Transport, TransportSettings, write_known_hosts,
};

use crate::common::fakes::{Fakes, HOST_KEY};

/// Quanto um teste espera antes de desistir: folgado para a máquina carregada.
pub const PATIENCE: std::time::Duration = std::time::Duration::from_secs(60);

pub struct Remote {
    pub dir: TempDir,
    pub fakes: Fakes,
}

impl Remote {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let fakes = Fakes::install(dir.path());
        Self { dir, fakes }
    }

    /// A pasta dos ambientes da instância.
    pub fn state(&self) -> PathBuf {
        self.dir.path().join("instancia").join("ssh")
    }

    /// A chave que o host falso mostra, como aceita.
    pub fn accepted() -> HostKey {
        HostKey::from_line(&format!("trama-vps {HOST_KEY}")).unwrap()
    }

    /// Grava o `known_hosts` da instância com a chave aceita do `vps`.
    pub fn accept(&self) {
        let key = Self::accepted();
        write_known_hosts(&self.state(), [("vps", &key)]).unwrap();
    }

    pub fn settings(
        &self,
        target: Target,
        auth: Auth,
        host_key: Option<HostKey>,
    ) -> TransportSettings {
        TransportSettings {
            name: "vps".to_owned(),
            target,
            state_dir: self.state(),
            search_path: Some(self.fakes.path()),
            auth,
            host_key,
            timing: SshTiming::default(),
        }
    }

    /// O transporte SSH do `vps`, com a chave aceita.
    pub fn ssh(&self, persist: &str, auth: Auth) -> Transport {
        self.accept();
        Transport::new(self.settings(
            Target::Ssh {
                destination: "ana@vps".to_owned(),
                persist: persist.to_owned(),
            },
            auth,
            Some(Self::accepted()),
        ))
        .unwrap()
    }

    pub fn docker(&self, command: &str) -> Transport {
        Transport::new(self.settings(
            Target::Docker {
                command: command.to_owned(),
                container: "app-1".to_owned(),
            },
            Auth::Default,
            None,
        ))
        .unwrap()
    }

    pub fn devcontainer(&self, folder: &str) -> Transport {
        Transport::new(self.settings(
            Target::Devcontainer {
                folder: folder.to_owned(),
            },
            Auth::Default,
            None,
        ))
        .unwrap()
    }
}

/// Espera a condição, sem passar da paciência.
pub async fn eventually(what: &str, mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(PATIENCE, async {
        while !condition() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what} não aconteceu a tempo"));
}
