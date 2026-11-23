//! Os marcadores de valor redigido nas tools de arquivo (J38, J51).
//!
//! O `edit_file` e o `apply_patch` trocam cada `[redacted:…]` do texto do modelo pelo valor que
//! ele esconde na leitura redigida do arquivo, feita com o conjunto de redação do momento. Um
//! marcador sem correspondência recusa a edição com um erro que diz como um comando obtém o valor
//! sozinho, sem que o modelo precise dele. Os marcadores de um trecho antigo podem cair em mais de
//! uma posição (J55): cada [`Choice`] é uma delas, e a tool fica com a única que casa uma vez.

use std::cell::OnceCell;
use std::path::Path;

use trama_core::Redactions;
use trama_core::redaction::{
    MAX_PLACEMENTS, Origin, Placement, Reading, Restorer, Source, Unmatched, Unplaced, has_marker,
};

/// O arquivo como as tools de arquivo o veem, com a leitura redigida feita só quando um texto do
/// modelo traz um marcador.
pub struct Markers<'a> {
    redactions: &'a Redactions,
    original: &'a str,
    /// A raiz do checkout da edição, cujo arquivo o erro de um marcador aponta primeiro.
    root: Option<&'a Path>,
    reading: OnceCell<Reading>,
}

impl<'a> Markers<'a> {
    /// O arquivo com este texto; um arquivo novo tem o texto vazio.
    pub const fn new(redactions: &'a Redactions, original: &'a str) -> Self {
        Self {
            redactions,
            original,
            root: None,
            reading: OnceCell::new(),
        }
    }

    /// O arquivo no checkout em `root`: o erro de um marcador aponta o arquivo dele que tem o
    /// valor, antes do de outro checkout que o processo já viu.
    #[must_use]
    pub const fn in_checkout(mut self, root: &'a Path) -> Self {
        self.root = Some(root);
        self
    }

    /// Um lado de uma edição, cujos marcadores são numerados do primeiro, na ordem do arquivo.
    pub fn side(&self) -> Side<'_, 'a> {
        self.side_at(Placement::default())
    }

    /// As duas pontas de uma edição para cada posição em que os marcadores dos textos antigos,
    /// que estavam em `place`, podem cair. Sem marcador nos textos antigos, a ordem do arquivo.
    pub fn choices(
        &self,
        old: &[&str],
        place: impl FnOnce() -> String,
    ) -> Result<Vec<Choice<'_, 'a>>, String> {
        if !old.iter().any(|text| has_marker(text)) {
            return Ok(vec![self.choice(Placement::default())]);
        }
        let placements = self.reading().placements(old).map_err(|unplaced| match unplaced {
            Unplaced::Unmatched(unmatched) => {
                unmatched_error(self, &unmatched, &place())
            }
            Unplaced::TooMany => format!(
                "The markers in {} can stand for more than {MAX_PLACEMENTS} combinations of the \
                 values the file has under those names; split the edit so each part has fewer \
                 markers.",
                place()
            ),
        })?;
        Ok(placements
            .into_iter()
            .map(|placement| self.choice(placement))
            .collect())
    }

    fn choice(&self, placement: Placement) -> Choice<'_, 'a> {
        Choice {
            old: self.side_at(placement.clone()),
            new: self.side_at(placement),
        }
    }

    const fn side_at(&self, placement: Placement) -> Side<'_, 'a> {
        Side {
            markers: self,
            placement,
            restorer: None,
        }
    }

    fn reading(&self) -> &Reading {
        self.reading
            .get_or_init(|| self.redactions.reading(self.original))
    }
}

/// Uma posição dos marcadores de um trecho antigo, com os dois lados da edição numerados por ela:
/// o texto novo segue as ocorrências que o antigo escolheu, na mesma ordem.
pub struct Choice<'m, 'a> {
    /// O trecho antigo.
    pub old: Side<'m, 'a>,
    /// O texto novo.
    pub new: Side<'m, 'a>,
}

/// Os textos de um lado de uma edição: o trecho antigo ou o texto novo.
pub struct Side<'m, 'a> {
    markers: &'m Markers<'a>,
    placement: Placement,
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
        let placement = &self.placement;
        let restorer = self
            .restorer
            .get_or_insert_with(|| markers.reading().restorer_at(placement.clone()));
        restorer
            .restore(text)
            .map_err(|unmatched| unmatched_error(markers, &unmatched, &place()))
    }
}

/// O erro de um marcador sem correspondência: o que ele é e como um comando obtém o valor.
fn unmatched_error(markers: &Markers<'_>, unmatched: &Unmatched, place: &str) -> String {
    let marker = &unmatched.marker;
    let redactions = markers.redactions;
    let origin = unmatched.label().and_then(|label| match markers.root {
        Some(root) => redactions.origin_in(label, root),
        None => redactions.origin(label),
    });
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
         so the edit would write the marker instead of the value. Copy each marker from a read \
         of the file: a marker the file does not have under that name, or more markers than the \
         file has, cannot be restored. {hint}"
    )
}

/// Como um comando obtém o valor com nome sozinho, pela origem dele.
fn named_hint(name: &str, source: Source, file: Option<&Path>) -> String {
    let is_mise = file.is_some_and(crate::sources::is_mise);
    let quoted = file.map(|file| shell_quoted(&file.display().to_string()));
    let file = file.map(Path::display);
    match (source, file) {
        (Source::Vault, _) => format!(
            "`{name}` is a secret of the Trama vault, and it is not in the terminal environment \
             either: ask the person to add it where it is needed."
        ),
        (Source::Provider, _) => format!(
            "`{name}` is the credential of a model provider, and it does not reach the terminal \
             environment: no command gets it on its own, so ask the person to provide it where \
             it is needed."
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
             `set -a; source {}; set +a`.",
            quoted.unwrap_or_default()
        ),
        (Source::CredentialFiles, Some(file)) => format!(
            "`{name}` comes from `{file}`: the CLI that reads that file gets it on its own."
        ),
        (Source::Checkout | Source::CredentialFiles, None) => {
            format!("`{name}` comes from a file of the checkout or of the home.")
        }
    }
}

/// O texto entre aspas simples do shell, com cada aspa simples dele escapada.
fn shell_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use trama_core::redaction::Source;

    use super::named_hint;

    #[test]
    fn the_source_hint_quotes_the_path_and_tells_mise_apart_by_the_reader() {
        let dotenv = named_hint(
            "TOKEN",
            Source::Checkout,
            Some(Path::new("/Meus Projetos/app's/.env")),
        );
        let mise = named_hint(
            "TOKEN",
            Source::Checkout,
            Some(Path::new("/Meus Projetos/app/mise.toml")),
        );

        assert!(
            dotenv.contains("`set -a; source '/Meus Projetos/app'\\''s/.env'; set +a`"),
            "{dotenv}"
        );
        assert!(mise.contains("mise exec"), "{mise}");
    }
}
