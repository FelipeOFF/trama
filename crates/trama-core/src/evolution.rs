//! Evolução de payload versionado na leitura.
//!
//! Um payload gravado em JSON leva junto a versão do formato. Ao ler, cada passo puro leva o JSON
//! de uma versão para a seguinte até a versão atual; quem leu regrava o resultado nela. O formato
//! muda sem `ALTER TABLE` em dados vivos.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Um passo puro de evolução: leva o JSON da versão `from` para a versão `from + 1`.
#[derive(Debug, Clone, Copy)]
pub struct Step {
    /// A versão que o passo lê.
    pub from: u32,
    /// O passo. Devolve o motivo quando o JSON não tem a forma da versão `from`.
    pub evolve: fn(Value) -> Result<Value, String>,
}

/// Um payload gravado com a versão do seu formato.
pub trait Evolving: Serialize + DeserializeOwned {
    /// O nome do payload, para os erros.
    const KIND: &'static str;
    /// A versão atual do formato.
    const CURRENT: u32;
    /// Os passos de evolução, um por versão antiga.
    const STEPS: &'static [Step];
}

/// Um payload lido na versão atual.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoded<T> {
    /// O payload.
    pub value: T,
    /// A versão gravada, se ela era antiga e o payload evoluiu; quem leu deve regravá-lo.
    pub evolved_from: Option<u32>,
}

/// Uma evolução que não chegou à versão atual.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EvolutionError {
    /// O payload foi gravado por um Trama mais novo, numa versão que este binário não conhece.
    #[error(
        "o payload {kind} está na versão {stored}, mais nova que a {current} que este binário conhece"
    )]
    TooNew {
        /// O payload.
        kind: &'static str,
        /// A versão gravada.
        stored: u32,
        /// A versão atual deste binário.
        current: u32,
    },
    /// Não há passo que leve o payload adiante a partir de uma versão antiga.
    #[error("falta o passo que evolui o payload {kind} a partir da versão {from}")]
    MissingStep {
        /// O payload.
        kind: &'static str,
        /// A versão sem passo.
        from: u32,
    },
    /// O JSON não tem a forma da versão em que estava, ou o payload não virou JSON.
    #[error("o payload {kind} na versão {version} é inválido: {reason}")]
    Malformed {
        /// O payload.
        kind: &'static str,
        /// A versão em que o JSON estava quando a leitura falhou.
        version: u32,
        /// Por que o JSON foi recusado.
        reason: String,
    },
}

fn malformed<T: Evolving>(version: u32, reason: impl ToString) -> EvolutionError {
    EvolutionError::Malformed {
        kind: T::KIND,
        version,
        reason: reason.to_string(),
    }
}

/// Serializa o payload na versão atual e devolve essa versão junto do JSON, para gravar os dois.
pub fn encode<T: Evolving>(value: &T) -> Result<(u32, String), EvolutionError> {
    let json = serde_json::to_string(value).map_err(|error| malformed::<T>(T::CURRENT, error))?;
    Ok((T::CURRENT, json))
}

/// Lê um payload gravado na versão `stored`, evoluindo-o até a versão atual.
pub fn decode<T: Evolving>(stored: u32, json: &str) -> Result<Decoded<T>, EvolutionError> {
    if stored > T::CURRENT {
        return Err(EvolutionError::TooNew {
            kind: T::KIND,
            stored,
            current: T::CURRENT,
        });
    }
    let mut value: Value =
        serde_json::from_str(json).map_err(|error| malformed::<T>(stored, error))?;
    let mut version = stored;
    while version < T::CURRENT {
        let step = T::STEPS.iter().find(|step| step.from == version).ok_or(
            EvolutionError::MissingStep {
                kind: T::KIND,
                from: version,
            },
        )?;
        value = (step.evolve)(value).map_err(|reason| malformed::<T>(version, reason))?;
        version += 1;
    }
    let value = serde_json::from_value(value).map_err(|error| malformed::<T>(version, error))?;
    Ok(Decoded {
        value,
        evolved_from: (stored < T::CURRENT).then_some(stored),
    })
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use serde_json::json;

    use super::*;

    /// Uma nota que mudou de formato duas vezes: v1 `{"texto"}`, v2 `{"text"}`, v3 `{"text",
    /// "pinned"}`.
    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct Note {
        text: String,
        pinned: bool,
    }

    fn rename_texto(value: Value) -> Result<Value, String> {
        let text = value.get("texto").cloned().ok_or("falta texto")?;
        Ok(json!({ "text": text }))
    }

    fn add_pinned(mut value: Value) -> Result<Value, String> {
        let object = value.as_object_mut().ok_or("não é objeto")?;
        object.insert("pinned".to_owned(), Value::Bool(false));
        Ok(value)
    }

    impl Evolving for Note {
        const KIND: &'static str = "note";
        const CURRENT: u32 = 3;
        const STEPS: &'static [Step] = &[
            Step {
                from: 1,
                evolve: rename_texto,
            },
            Step {
                from: 2,
                evolve: add_pinned,
            },
        ];
    }

    #[test]
    fn a_v1_payload_goes_through_every_step_up_to_v3() {
        let decoded = decode::<Note>(1, r#"{"texto":"olá"}"#).unwrap();

        assert_eq!(
            decoded,
            Decoded {
                value: Note {
                    text: "olá".to_owned(),
                    pinned: false,
                },
                evolved_from: Some(1),
            }
        );
    }

    #[test]
    fn an_encoded_payload_is_at_the_current_version_and_reads_back_without_evolving() {
        let note = Note {
            text: "fixada".to_owned(),
            pinned: true,
        };

        let (version, json) = encode(&note).unwrap();

        assert_eq!(version, 3);
        assert_eq!(json, r#"{"text":"fixada","pinned":true}"#);
        assert_eq!(
            decode::<Note>(version, &json).unwrap(),
            Decoded {
                value: note,
                evolved_from: None,
            }
        );
    }

    /// A mesma nota, mas sem o passo da v1 para a v2.
    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(transparent)]
    struct Gapped(Note);

    impl Evolving for Gapped {
        const KIND: &'static str = "gapped";
        const CURRENT: u32 = 3;
        const STEPS: &'static [Step] = &[Step {
            from: 2,
            evolve: add_pinned,
        }];
    }

    #[test]
    fn a_missing_step_stops_the_evolution() {
        let error = decode::<Gapped>(1, r#"{"texto":"sem passo"}"#).unwrap_err();

        assert_eq!(
            error,
            EvolutionError::MissingStep {
                kind: "gapped",
                from: 1,
            }
        );
    }

    #[test]
    fn a_payload_without_the_shape_of_its_version_is_malformed() {
        let error = decode::<Note>(1, r#"{"text":"já no formato da v2"}"#).unwrap_err();

        assert_eq!(
            error,
            EvolutionError::Malformed {
                kind: "note",
                version: 1,
                reason: "falta texto".to_owned(),
            }
        );
        assert!(matches!(
            decode::<Note>(3, "não é json").unwrap_err(),
            EvolutionError::Malformed { version: 3, .. }
        ));
    }

    #[test]
    fn a_payload_newer_than_the_binary_is_refused() {
        let error = decode::<Note>(4, r#"{"text":"do futuro","pinned":false}"#).unwrap_err();

        assert_eq!(
            error,
            EvolutionError::TooNew {
                kind: "note",
                stored: 4,
                current: 3,
            }
        );
    }
}
