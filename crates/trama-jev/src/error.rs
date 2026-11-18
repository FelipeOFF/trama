//! As falhas da compactação. Quem chama decide se cai para outro método.

/// Por que a compactação pelo Jev não terminou.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum JevError {
    /// Não há chave da `TypeSafe` para o request.
    #[error("a chave da TypeSafe não está configurada (TYPESAFE_API_KEY)")]
    MissingApiKey,
    /// O System One respondeu um status fora de 2xx; o corpo vem cortado em 200 caracteres.
    #[error("o Jev recusou o request ({status}): {body}")]
    Status { status: u16, body: String },
    /// O corpo da resposta não é JSON.
    #[error("o Jev respondeu um JSON malformado")]
    MalformedJson,
    /// O corpo é JSON, mas sem um objeto `answers`.
    #[error("a resposta do Jev não tem answers")]
    MissingAnswers,
    /// Falta a resposta de uma pergunta, ou ela não traz um `noul` numérico.
    #[error("resposta inválida do Jev para {name}")]
    InvalidAnswer { name: String },
    /// Nem o último estágio de encolhimento fez o estado caber.
    #[error("o histórico não cabe no Jev (~{tokens} tokens depois de encolher, limite {limit})")]
    StateTooLarge { tokens: usize, limit: f64 },
    /// O estado sozinho já ocupa o request e não sobra lugar para uma pergunta.
    #[error("o estado não deixa espaço para as perguntas (~{state_tokens} de {limit} tokens)")]
    NoRoomForQuestions { state_tokens: f64, limit: f64 },
    /// A entrada de uma call é `null`, que não tem chaves para resumir numa linha.
    #[error("a entrada da tool call {id} não é um objeto")]
    InvalidToolInput { id: String },
    /// O transporte não entregou o request ou não leu a resposta.
    #[error("falha ao falar com o Jev: {0}")]
    Transport(String),
}
