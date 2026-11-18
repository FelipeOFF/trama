//! As config options da sessão, como modo e modelo, no formato do Trama (G10).

use agent_client_protocol::v2::schema;
use trama_core::external::{
    ConfigCategory, ConfigChoice, ConfigChoices, ConfigGroup, ConfigOption, ConfigValue,
};

/// O valor que a thread quer numa config option.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigSetting {
    /// Uma das escolhas de uma opção de lista, pelo `value` dela.
    Select(String),
    /// Ligado ou desligado.
    Boolean(bool),
}

impl ConfigSetting {
    /// Se a opção aceita este valor: uma das escolhas da lista, ou ligado e desligado.
    pub(crate) fn fits(&self, option: &ConfigOption) -> bool {
        match (&option.value, self) {
            (ConfigValue::Select { choices, .. }, ConfigSetting::Select(value)) => {
                let listed = |choice: &ConfigChoice| choice.value == *value;
                match choices {
                    ConfigChoices::Ungrouped(choices) => choices.iter().any(listed),
                    ConfigChoices::Grouped(groups) => {
                        groups.iter().flat_map(|group| &group.choices).any(listed)
                    }
                }
            }
            (ConfigValue::Boolean { .. }, ConfigSetting::Boolean(_)) => true,
            _ => false,
        }
    }

    /// O valor como ele vai no fio.
    pub(crate) fn wire(&self) -> schema::SessionConfigOptionValue {
        match self {
            ConfigSetting::Select(value) => schema::SessionConfigOptionValue::id(value.as_str()),
            ConfigSetting::Boolean(value) => schema::SessionConfigOptionValue::boolean(*value),
        }
    }
}

impl std::fmt::Display for ConfigSetting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigSetting::Select(value) => f.write_str(value),
            ConfigSetting::Boolean(value) => write!(f, "{value}"),
        }
    }
}

/// As opções que o agente anunciou; uma de tipo que o Trama não conhece fica de fora.
pub(crate) fn options(options: Vec<schema::SessionConfigOption>) -> Vec<ConfigOption> {
    options.into_iter().filter_map(option).collect()
}

fn option(option: schema::SessionConfigOption) -> Option<ConfigOption> {
    use schema::SessionConfigKind as Kind;
    let value = match option.kind {
        Kind::Select(select) => {
            let Some(choices) = choices(select.options) else {
                return skipped(&option.config_id);
            };
            ConfigValue::Select {
                current_value: select.current_value.to_string(),
                choices,
            }
        }
        Kind::Boolean(boolean) => ConfigValue::Boolean {
            current_value: boolean.current_value,
        },
        _ => return skipped(&option.config_id),
    };
    Some(ConfigOption {
        config_id: option.config_id.to_string(),
        name: option.name,
        description: option.description,
        category: option.category.and_then(category),
        value,
    })
}

/// A categoria, quando é uma das que o Trama conhece.
fn category(category: schema::SessionConfigOptionCategory) -> Option<ConfigCategory> {
    use schema::SessionConfigOptionCategory as Category;
    match category {
        Category::Mode => Some(ConfigCategory::Mode),
        Category::Model => Some(ConfigCategory::Model),
        Category::ModelConfig => Some(ConfigCategory::ModelConfig),
        Category::ThoughtLevel => Some(ConfigCategory::ThoughtLevel),
        _ => None,
    }
}

fn choices(options: schema::SessionConfigSelectOptions) -> Option<ConfigChoices> {
    use schema::SessionConfigSelectOptions as Options;
    let choices = match options {
        Options::Ungrouped(options) => ConfigChoices::Ungrouped(map(options)),
        Options::Grouped(groups) => ConfigChoices::Grouped(
            groups
                .into_iter()
                .map(|group| ConfigGroup {
                    group_id: group.group_id.to_string(),
                    name: group.name,
                    choices: map(group.options),
                })
                .collect(),
        ),
        _ => return None,
    };
    Some(choices)
}

fn map(options: Vec<schema::SessionConfigSelectOption>) -> Vec<ConfigChoice> {
    options
        .into_iter()
        .map(|option| ConfigChoice {
            value: option.value.to_string(),
            name: option.name,
            description: option.description,
        })
        .collect()
}

fn skipped(config_id: &schema::SessionConfigId) -> Option<ConfigOption> {
    tracing::warn!("skipped the config option {config_id}, of a type the Trama does not know");
    None
}

/// Confere a escolha contra as opções anunciadas antes de enviá-la.
pub(crate) fn validate(
    options: &[ConfigOption],
    config_id: &str,
    setting: &ConfigSetting,
) -> Result<(), crate::Error> {
    let option = options
        .iter()
        .find(|option| option.config_id == config_id)
        .ok_or_else(|| crate::Error::UnknownConfigOption {
            config_id: config_id.to_owned(),
        })?;
    if !setting.fits(option) {
        return Err(crate::Error::UnlistedConfigValue {
            config_id: config_id.to_owned(),
            value: setting.to_string(),
        });
    }
    Ok(())
}
