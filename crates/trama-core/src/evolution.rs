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
#[path = "evolution_tests.rs"]
mod tests;
