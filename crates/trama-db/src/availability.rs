//! A disponibilidade das ações que a pessoa pode pedir e que podem não valer agora: quem as mostra
//! pergunta antes e desabilita a ação com o motivo.

/// Se uma ação pode rodar agora; sem poder, o motivo `R`.
///
/// A consulta de disponibilidade e a ação decidem pela mesma função: chamada mesmo assim, a ação
/// não grava nada e devolve o mesmo motivo como erro.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionAvailability<R> {
    /// A ação pode rodar.
    Available,
    /// A ação não pode rodar agora; quem a mostra a desabilita com o motivo.
    Unavailable(R),
}

impl<R> From<Option<R>> for ActionAvailability<R> {
    /// Indisponível com o motivo, quando há um.
    fn from(reason: Option<R>) -> Self {
        match reason {
            Some(reason) => ActionAvailability::Unavailable(reason),
            None => ActionAvailability::Available,
        }
    }
}
