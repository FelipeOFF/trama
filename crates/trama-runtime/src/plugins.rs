//! Os plugins do Claude Code no Trama (I06, I14 e I15 do grill do M4b).
//!
//! Com [`CLAUDE_CODE_SETTING`] ligada, o Trama lê os plugins que o Claude Code instalou para o
//! checkout e carrega os habilitados, com o `enabledPlugins` dos arquivos do Claude Code e, por
//! cima, o [`ENABLED_PLUGINS_SETTING`] das settings do Trama, da instância e do workspace. Os
//! plugins são relidos com as outras fontes: os hooks a cada rodada.

use std::path::{Path, PathBuf};

use serde_json::Value;
use trama_extensions::{ClaudeSettings, Homes, Plugins};

use crate::Settings;
use crate::hooks::CLAUDE_CODE_SETTING;

/// A setting que liga e desliga cada plugin pelo id só no Trama, como a camada de flag do Claude
/// Code.
pub const ENABLED_PLUGINS_SETTING: &str = trama_extensions::claude_code::ENABLED_PLUGINS;

/// Os plugins que o Claude Code instalou para o checkout em `checkout`, ou só os do usuário sem
/// ele, com os arquivos do Claude Code já lidos em `claude` e o [`ENABLED_PLUGINS_SETTING`] de
/// cada arquivo de settings do Trama por cima. Nenhum sem HOME.
pub fn read(
    settings: &Settings,
    home: Option<&Path>,
    checkout: Option<&Path>,
    claude: &ClaudeSettings,
) -> Plugins {
    let Some(home) = home else {
        return Plugins::default();
    };
    let trama: Vec<(PathBuf, Value)> = settings
        .each_file(ENABLED_PLUGINS_SETTING)
        .into_iter()
        .map(|(_, file, enabled)| (file.to_path_buf(), enabled.clone()))
        .collect();
    Plugins::read(&Homes::new(home), checkout, claude, &trama)
}

/// Se as fontes do Claude Code, e com elas os plugins, estão ligadas.
pub fn claude_code_enabled(settings: &Settings) -> bool {
    settings
        .get::<bool>(CLAUDE_CODE_SETTING)
        .ok()
        .flatten()
        .unwrap_or(true)
}
