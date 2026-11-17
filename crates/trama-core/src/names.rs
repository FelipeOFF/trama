//! Os nomes com que os valores fixos do Trama ficam gravados, e a leitura deles de volta.

/// Um texto que não é o nome de nenhum valor conhecido.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{value:?} não é um valor conhecido de {kind}")]
pub struct UnknownName {
    /// O tipo procurado, como `StopReason`.
    pub kind: &'static str,
    /// O texto lido.
    pub value: String,
}

/// O valor de `all` cujo nome é `text`.
pub(crate) fn parse<T: Copy>(
    all: &[T],
    name: fn(T) -> &'static str,
    kind: &'static str,
    text: &str,
) -> Result<T, UnknownName> {
    all.iter()
        .copied()
        .find(|value| name(*value) == text)
        .ok_or_else(|| UnknownName {
            kind,
            value: text.to_owned(),
        })
}
