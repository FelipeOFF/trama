//! O arquivo de settings de sistema do Gemini CLI, por onde o Trama entrega a ele os hooks do
//! conjunto dele (I49, I61). O Gemini CLI lê as settings no `initialize` e de novo em cada
//! `session/new`, e a sessão fica com o que leu até acabar.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use tokio::sync::{Mutex, MutexGuard};

use crate::Error;

/// O que o Trama entrega ao Gemini CLI numa sessão: o arquivo de settings de sistema inteiro,
/// gravado antes do `session/new`. O padrão é um objeto vazio.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GeminiOverlay {
    /// As settings no schema do Gemini CLI, como os `hooks` por evento.
    pub settings: Map<String, Value>,
}

/// O arquivo de settings de um processo do Gemini CLI. Uma sessão grava e abre de cada vez, para
/// a outra não trocar o arquivo antes de o Gemini CLI ler o da primeira.
#[derive(Debug)]
pub struct SettingsFile {
    path: PathBuf,
    turn: Mutex<()>,
}

impl SettingsFile {
    pub fn new(path: &Path) -> Self {
        Self {
            path: path.to_owned(),
            turn: Mutex::new(()),
        }
    }

    /// Grava as settings da sessão e segura o arquivo até quem chama soltar a guarda, depois que o
    /// agente responde à abertura da sessão.
    pub async fn write(&self, overlay: &GeminiOverlay) -> Result<MutexGuard<'_, ()>, Error> {
        let turn = self.turn.lock().await;
        let failed = |source| Error::SessionSettings {
            path: self.path.clone(),
            source,
        };
        let text = serde_json::to_vec_pretty(&overlay.settings).map_err(std::io::Error::from);
        // Escrito ao lado e renomeado: o Gemini CLI nunca lê o arquivo pela metade.
        let partial = self.path.with_extension("partial");
        std::fs::write(&partial, text.map_err(failed)?).map_err(failed)?;
        std::fs::rename(&partial, &self.path).map_err(failed)?;
        Ok(turn)
    }
}
