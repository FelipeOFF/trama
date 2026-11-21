//! Os plugins do Claude Code no Trama (I06, I14 e I15 do grill do M4b).
//!
//! Com [`CLAUDE_CODE_SETTING`] ligada, o Trama lê os plugins que o Claude Code instalou para o
//! checkout e carrega os habilitados, com o `enabledPlugins` dos arquivos do Claude Code e, por
//! cima, o [`ENABLED_PLUGINS_SETTING`] das settings do Trama, da instância e do workspace. Os
//! plugins são relidos com as outras fontes: os hooks a cada rodada, e as skills e os commands a
//! cada turno, com o catálogo de skills.

use std::path::{Path, PathBuf};

use serde_json::Value;
use trama_extensions::{ClaudeSettings, Homes, Plugins};

use crate::hooks::CLAUDE_CODE_SETTING;
use crate::{Runtime, RuntimeError, Settings};

/// A setting que liga e desliga cada plugin pelo id só no Trama, como a camada de flag do Claude
/// Code.
pub const ENABLED_PLUGINS_SETTING: &str = trama_extensions::claude_code::ENABLED_PLUGINS;

/// O que as settings do Trama decidem nos plugins: o [`ENABLED_PLUGINS_SETTING`] de cada arquivo,
/// do que vale menos para o que vale mais.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginSettings {
    enabled: Vec<(PathBuf, Value)>,
}

impl PluginSettings {
    /// O que as settings decidem nos plugins, ou `None` com [`CLAUDE_CODE_SETTING`] desligada, em
    /// que nenhum plugin carrega.
    pub fn read(settings: &Settings) -> Option<Self> {
        claude_code_enabled(settings).then(|| Self {
            enabled: settings
                .each_file(ENABLED_PLUGINS_SETTING)
                .into_iter()
                .map(|(_, file, enabled)| (file.to_path_buf(), enabled.clone()))
                .collect(),
        })
    }

    /// Os plugins que o Claude Code instalou para o checkout em `checkout`, ou só os do usuário
    /// sem ele, com os arquivos do Claude Code já lidos em `claude` e as settings do Trama por
    /// cima. Nenhum sem HOME.
    pub fn plugins(
        &self,
        home: Option<&Path>,
        checkout: Option<&Path>,
        claude: &ClaudeSettings,
    ) -> Plugins {
        home.map_or_else(Plugins::default, |home| {
            Plugins::read(&Homes::new(home), checkout, claude, &self.enabled)
        })
    }

    /// Os plugins do checkout, com os arquivos do Claude Code dele lidos agora.
    pub fn load(&self, home: Option<&Path>, checkout: Option<&Path>) -> Plugins {
        let claude = ClaudeSettings::read(home.map(Homes::new).as_ref(), checkout);
        self.plugins(home, checkout, &claude)
    }
}

/// Os plugins do checkout com as settings e os arquivos do Claude Code já lidos.
pub fn read(
    settings: &Settings,
    home: Option<&Path>,
    checkout: Option<&Path>,
    claude: &ClaudeSettings,
) -> Plugins {
    PluginSettings::read(settings)
        .map(|plugins| plugins.plugins(home, checkout, claude))
        .unwrap_or_default()
}

/// Se as fontes do Claude Code, e com elas os plugins, estão ligadas.
pub fn claude_code_enabled(settings: &Settings) -> bool {
    settings
        .get::<bool>(CLAUDE_CODE_SETTING)
        .ok()
        .flatten()
        .unwrap_or(true)
}

impl Runtime {
    /// Os plugins que o Claude Code instalou e que um turno num checkout deste diretório veria
    /// (I44), ligados ou não, com as settings do workspace quando o diretório está num; fora de um
    /// workspace, só os instalados para o usuário. `None` com [`CLAUDE_CODE_SETTING`] desligada,
    /// em que nenhum plugin carrega.
    pub async fn plugins(&self, dir: impl Into<PathBuf>) -> Result<Option<Plugins>, RuntimeError> {
        let (settings, checkout) = self.checkout_settings(dir).await?;
        let home = self.inner.home.as_deref();
        Ok(PluginSettings::read(&settings).map(|plugins| plugins.load(home, checkout.as_deref())))
    }
}
