//! Os marcadores de valor redigido nas tools de arquivo (J38, J51).
//!
//! O `edit_file` e o `apply_patch` trocam cada `[redacted:…]` do texto do modelo pelo valor que
//! ele esconde na leitura redigida do arquivo, feita com o conjunto de redação do momento. Um
//! marcador sem correspondência recusa a edição com um erro que diz como um comando obtém o valor
//! sozinho, sem que o modelo precise dele.

use std::cell::OnceCell;
use std::path::Path;

use trama_core::Redactions;
use trama_core::redaction::{Origin, Reading, Restorer, Source, Unmatched, has_marker};

/// O arquivo como as tools de arquivo o veem, com a leitura redigida feita só quando um texto do
/// modelo traz um marcador.
pub struct Markers<'a> {
    redactions: &'a Redactions,
    original: &'a str,
    reading: OnceCell<Reading>,
}

impl<'a> Markers<'a> {
    /// O arquivo com este texto; um arquivo novo tem o texto vazio.
    pub const fn new(redactions: &'a Redactions, original: &'a str) -> Self {
        Self {
            redactions,
            original,
            reading: OnceCell::new(),
        }
    }

    /// Um lado de uma edição, cujos marcadores são numerados do primeiro.
    pub const fn side(&self) -> Side<'_, 'a> {
        Side {
            markers: self,
            restorer: None,
        }
    }

    fn reading(&self) -> &Reading {
        self.reading
            .get_or_init(|| self.redactions.reading(self.original))
    }
}

/// Os textos de um lado de uma edição: o trecho antigo ou o texto novo.
pub struct Side<'m, 'a> {
    markers: &'m Markers<'a>,
    restorer: Option<Restorer<'m>>,
}

impl Side<'_, '_> {
    /// O texto com cada marcador trocado pelo valor. O erro explica ao modelo o marcador sem
    /// correspondência, que estava em `place`.
    pub fn restore(
        &mut self,
        text: &str,
        place: impl FnOnce() -> String,
    ) -> Result<String, String> {
        if !has_marker(text) {
            return Ok(text.to_owned());
        }
        let markers = self.markers;
        let restorer = self
            .restorer
            .get_or_insert_with(|| markers.reading().restorer());
        restorer
            .restore(text)
            .map_err(|unmatched| unmatched_error(markers.redactions, &unmatched, &place()))
    }
}

/// O erro de um marcador sem correspondência: o que ele é e como um comando obtém o valor.
fn unmatched_error(redactions: &Redactions, unmatched: &Unmatched, place: &str) -> String {
    let marker = &unmatched.marker;
    let origin = unmatched.label().and_then(|label| redactions.origin(label));
    let hint = match (unmatched.label(), origin) {
        (Some(name), Some(Origin::Named { source, file })) => {
            named_hint(name, source, file.as_deref())
        }
        (_, Some(Origin::Pattern)) => {
            "A token pattern redacted it, and its origin is unknown.".to_owned()
        }
        _ => "Its origin is unknown.".to_owned(),
    };
    format!(
        "`{marker}` in {place} is a redacted value that has no match in the file as it is now, \
         so the edit would write the marker instead of the value. Copy each marker only to where \
         the file has it, without changing its order. {hint}"
    )
}

/// Como um comando obtém o valor com nome sozinho, pela origem dele.
fn named_hint(name: &str, source: Source, file: Option<&Path>) -> String {
    let is_mise = file.is_some_and(|file| file.file_name().is_some_and(|name| name == "mise.toml"));
    let file = file.map(Path::display);
    match (source, file) {
        (Source::Vault, _) => format!(
            "`{name}` is a secret of the Trama vault, and it is not in the terminal environment \
             either: ask the person to add it where it is needed."
        ),
        (Source::Process, _) => format!(
            "`{name}` is an environment variable of the process: a terminal command gets it as \
             `${name}`."
        ),
        (Source::Checkout, Some(file)) if is_mise => format!(
            "`{name}` comes from the `[env]` of `{file}`: a command gets it by running through \
             mise, as in `mise exec -- <command>`."
        ),
        (Source::Checkout, Some(file)) => format!(
            "`{name}` comes from `{file}`: a command gets it by loading that file, as in \
             `set -a; source {file}; set +a`."
        ),
        (Source::CredentialFiles, Some(file)) => format!(
            "`{name}` comes from `{file}`: the CLI that reads that file gets it on its own."
        ),
        (Source::Checkout | Source::CredentialFiles, None) => {
            format!("`{name}` comes from a file of the checkout or of the home.")
        }
    }
}
