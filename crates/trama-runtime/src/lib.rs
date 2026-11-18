//! O motor do Trama: executa os turnos das threads (H01).
//!
//! Um [`Runtime`] abre o banco de uma [`Instance`] e é o dono único dele: a conexão fica numa
//! thread própria, e o código async fala com ela por mensagens. O runtime resolve o workspace de
//! um diretório, abre threads ou manda o prompt a uma que já existe e executa os turnos delas
//! contra o provider, gravando o parcial da resposta enquanto ela chega (H20) e o fim do turno
//! numa transação só. O prompt de sistema é montado no início de cada turno, com as instruções
//! pessoais e as do projeto relidas do disco (H16, H30). O runtime também lista as threads de um
//! workspace e lê o transcript delas.
//!
//! O [`auth::Auth`] cuida das credenciais e dos logins da instância sem abrir o banco: as chaves
//! de API, os logins por assinatura e o Claude Agent. A chave de cifra das credenciais fica no
//! keychain, ou no arquivo de [`KEY_FILE_VAR`].
//!
//! Cada turno em execução tem um [`TurnHandle`]: os [`TurnEvent`]s chegam por ele enquanto o
//! turno anda, e o [`TurnOutcome`] sai dele no fim. O CLI e a UI são clientes desta API.
//!
//! O crate é assíncrono, sobre tokio: o runtime precisa ser aberto e usado dentro de um runtime
//! tokio.

pub mod auth;
mod bridge;
mod credentials;
mod draft;
mod error;
mod instance;
mod instructions;
mod model;
mod options;
mod provider_turn;
mod runtime;
mod system_prompt;
mod threads;
mod turn;

pub use credentials::KEY_FILE_VAR;
pub use error::RuntimeError;
pub use instance::Instance;
pub use model::{DEFAULT_MODEL, DEFAULT_PROVIDER};
pub use options::Options;
pub use runtime::{Runtime, WorkspaceOpened};
pub use threads::ThreadSummary;
pub use trama_db::{OpenWarning, Opened, Transcript, TurnRecord};
pub use trama_llm::CancellationToken;
pub use turn::{Prompt, TurnEvent, TurnHandle, TurnOutcome};
