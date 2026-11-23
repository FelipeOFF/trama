//! O pânico do cliente vai ao stderr da sessão, que o Trama mostra no erro de uma sessão que
//! fechou e que pode chegar ao modelo: a mensagem sai redigida com o conjunto da sessão, como as
//! respostas, e, antes do `initialize`, com os padrões embutidos.

use std::io::Write as _;
use std::sync::OnceLock;

use trama_core::Redactions;

static REDACTIONS: OnceLock<Redactions> = OnceLock::new();

/// Troca a mensagem padrão de pânico pela redigida.
pub fn install() {
    std::panic::set_hook(Box::new(|info| {
        let _ = writeln!(std::io::stderr(), "{}", shown(&info.to_string()));
    }));
}

/// O conjunto da sessão que redige os pânicos daqui em diante.
pub fn redact_with(redactions: Redactions) {
    let _ = REDACTIONS.set(redactions);
}

fn shown(text: &str) -> String {
    match REDACTIONS.get() {
        Some(redactions) => redactions.text(text).into_owned(),
        None => Redactions::new().text(text).into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use trama_core::Redactions;

    use super::{redact_with, shown};

    #[test]
    fn a_panic_message_comes_out_redacted_by_the_patterns_and_then_by_the_session() {
        let token = ["ghp_", "aB3dE5fG7hJ9kL1mN3pQ5rS7tU9vW1xY3zA5"].concat();
        assert_eq!(
            shown(&format!("panicked at x: {token}")),
            "panicked at x: [redacted:github-token]"
        );
        let redactions = Redactions::new();
        redactions.replace_vault([("API_TOKEN".to_owned(), "valor-da-sessao-123".to_owned())]);

        redact_with(redactions);

        assert_eq!(
            shown("panicked at x: valor-da-sessao-123"),
            "panicked at x: [redacted:API_TOKEN]"
        );
    }
}
