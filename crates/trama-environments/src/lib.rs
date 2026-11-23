//! O cliente dos ambientes do Trama (J09, J31, R11, R12): o transporte até um ambiente remoto, o
//! envio do `trama-remote` e a sessão JSON-RPC com ele. O runtime e o CLI o usam; aqui não há
//! banco, settings nem credenciais guardadas, só o que o chamador dá.
//!
//! - **SSH:** o `ssh` do sistema, sem `-F`, para valerem o `~/.ssh/config`, o `ssh-agent` e o
//!   `ProxyJump` da pessoa. Uma conexão mestra por ambiente, com o socket numa pasta `0700` da
//!   instância, fica viva pelo `ControlPersist`; as outras chamadas passam por ela. A chave do host é
//!   conferida contra o `known_hosts` da instância, com conferência estrita, e só uma conexão sem
//!   autenticação, a do [`Transport::scan_host_key`], lê a chave que o host mostra.
//! - **Container:** a CLI compatível com o Docker, com `cp` e `exec -i`, num container que já roda.
//! - **Devcontainer:** o `devcontainer exec`, com o binário pela entrada do próprio exec.
//!
//! Nenhuma variável do processo local vai ao ambiente: o `ssh` vai sem `SendEnv` nem `SetEnv`, e os
//! `exec` vão sem `-e` nem `--remote-env` (J29).

mod client;
mod error;
mod host_key;
mod install;
mod platform;
mod program;
mod session;
mod shell;
mod ssh;
mod transport;

pub use client::Client;
pub use error::Error;
pub use host_key::{HostKey, KNOWN_HOSTS, write_known_hosts};
pub use install::{Installed, install, local_sha256};
pub use platform::Platform;
pub use session::Session;
pub use transport::{Auth, SshTiming, Target, Transport, TransportSettings};
