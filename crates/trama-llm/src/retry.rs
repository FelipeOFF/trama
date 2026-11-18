//! A política de retry do stream (F03, F04).

use std::hash::{BuildHasher, RandomState};
use std::time::Duration;

use trama_core::{Clock, FailureCategory, SystemClock, Timestamp};

use crate::Failure;

/// Como o stream repete as falhas temporárias.
///
/// O padrão é o da referência. Os testes trocam por esperas curtas.
///
/// As repetições do stream contam juntas, como na referência: a espera da n-ésima e o limite de
/// cada tipo de erro olham quantas vezes o request já foi refeito, por qualquer falha.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RetryPolicy {
    /// A espera da primeira repetição de um erro do provider sem `retry-after`; dobra a cada
    /// nova tentativa, até [`RetryPolicy::provider_max_delay`].
    pub provider_delay: Duration,
    /// O teto da espera de um erro do provider sem `retry-after`.
    pub provider_max_delay: Duration,
    /// Quantas vezes um erro do provider é repetido.
    pub provider_retries: u32,
    /// A espera da primeira repetição de um erro de rede ou de stream; dobra a cada nova
    /// tentativa.
    pub network_delay: Duration,
    /// Quantas vezes um erro de rede ou de stream é repetido.
    pub network_retries: u32,
    /// O jitter máximo, como fração da espera: a espera cresce entre 0 e esta fração.
    pub jitter: f64,
    /// O maior `retry-after` de um limite de uso que ainda é esperado dentro do stream. Acima
    /// dele, o stream termina com o horário de volta.
    pub rate_limit_cutoff: Duration,
}

impl RetryPolicy {
    /// A política que nunca repete: cada falha termina o stream.
    pub fn never() -> Self {
        Self {
            provider_retries: 0,
            network_retries: 0,
            ..Self::default()
        }
    }
}

impl Default for RetryPolicy {
    /// A política da referência: erro do provider com `min(5 s × 2^(n−1), 40 s)` até 4 vezes,
    /// rede com `0,2 s × 2^n` até 5 vezes, jitter de até 10% e corte do limite de uso em 60 s.
    fn default() -> Self {
        Self {
            provider_delay: Duration::from_secs(5),
            provider_max_delay: Duration::from_secs(40),
            provider_retries: 4,
            network_delay: Duration::from_millis(200),
            network_retries: 5,
            jitter: 0.1,
            rate_limit_cutoff: Duration::from_secs(60),
        }
    }
}

/// O que um adapter acrescenta às falhas temporárias da regra comum (F03), como o 404 da `OpenAI`.
pub type Transient = fn(&Failure) -> bool;

/// A regra comum sozinha: nenhum adapter acrescenta nada.
pub const fn no_more(_: &Failure) -> bool {
    false
}

/// O que o stream faz depois de uma tentativa que falhou.
#[derive(Debug)]
pub enum Next {
    /// Refaz o request depois da espera, descartando a tentativa que falhou.
    Retry { wait: Duration, failure: Failure },
    /// Termina com a falha.
    End(Failure),
}

impl RetryPolicy {
    /// O que fazer com a tentativa que falhou com `failure`, depois de `retries` repetições.
    /// `transient` diz as falhas que o adapter repete além das da regra comum.
    ///
    /// Um limite de uso que volta depois do corte termina com o instante de volta (F04).
    pub(crate) fn next(&self, mut failure: Failure, retries: u32, transient: Transient) -> Next {
        if failure.category == FailureCategory::RateLimited
            && let Some(retry_after) = failure.retry_after
            && retry_after > self.rate_limit_cutoff
        {
            failure.resume_at = Some(later(SystemClock.now(), retry_after));
            return Next::End(failure);
        }
        match self.wait(&failure, retries, transient) {
            Some(wait) => Next::Retry {
                wait: with_jitter(wait, self.jitter),
                failure,
            },
            None => Next::End(failure),
        }
    }

    /// Quanto esperar antes de refazer o request que falhou com `failure`, depois de `retries`
    /// repetições; `None` quando a falha termina o stream.
    fn wait(&self, failure: &Failure, retries: u32, transient: Transient) -> Option<Duration> {
        match failure.category {
            FailureCategory::BillingOrQuota => return None,
            FailureCategory::Network => {
                return (retries < self.network_retries)
                    .then(|| doubled(self.network_delay, retries));
            }
            _ => {}
        }
        if !(is_transient(failure) || transient(failure)) || retries >= self.provider_retries {
            return None;
        }
        let curve = || doubled(self.provider_delay, retries).min(self.provider_max_delay);
        Some(failure.retry_after.unwrap_or_else(curve))
    }
}

/// Se a falha do provider é temporária (F03): pela categoria, pelo status ou por ter
/// `retry-after`.
const fn is_transient(failure: &Failure) -> bool {
    let category = matches!(
        failure.category,
        FailureCategory::RateLimited
            | FailureCategory::Overloaded
            | FailureCategory::Timeout
            | FailureCategory::ServerError
    );
    let status = matches!(failure.status, Some(408 | 425 | 429 | 500..=599));
    category || status || failure.retry_after.is_some()
}

/// `delay × 2^times`, sem estourar.
const fn doubled(delay: Duration, times: u32) -> Duration {
    delay.saturating_mul(2_u32.saturating_pow(times))
}

/// O instante `duration` depois de `instant`.
fn later(instant: Timestamp, duration: Duration) -> Timestamp {
    let millis = i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
    Timestamp::from_millis(instant.as_millis().saturating_add(millis))
}

/// A espera mais um acréscimo sorteado entre 0 e `fraction` dela. Uma fração negativa ou que
/// não seja número não acrescenta nada.
fn with_jitter(wait: Duration, fraction: f64) -> Duration {
    let extra = wait.as_secs_f64() * fraction.max(0.0) * unit_random();
    wait.saturating_add(Duration::try_from_secs_f64(extra).unwrap_or_default())
}

/// Um número sorteado em `[0, 1)`.
///
/// Cada `RandomState` nasce com chaves novas, então o hash de um valor fixo já é sorteado; o
/// jitter não precisa de mais que isso.
#[allow(
    clippy::cast_precision_loss,
    reason = "O deslocamento limita o numerador a 53 bits; ambos os operandos são exatos em f64."
)]
fn unit_random() -> f64 {
    let bits = RandomState::new().hash_one(0_u8);
    // Os 53 bits de cima cabem na mantissa de um `f64` sem arredondar para 1.
    (bits >> 11) as f64 / (1_u64 << 53) as f64
}
