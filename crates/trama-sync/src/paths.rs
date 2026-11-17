//! As regras de caminho que valem em toda entrada e saída da árvore: o disco, a revisão git e o
//! pacote de mudanças.
//!
//! Nenhuma diferencia maiúsculas: num disco que não as diferencia, como o do macOS, `.GIT` é a
//! mesma pasta que `.git`, e `API/x` cai dentro de `api`.

use std::path::PathBuf;

/// Se a parte de um caminho é uma pasta `.git`, que nunca entra na árvore.
pub(crate) fn is_git(part: &str) -> bool {
    part.eq_ignore_ascii_case(".git")
}

/// Se o caminho, separado por `/`, passa por uma pasta `.git`.
pub(crate) fn through_git(path: &str) -> bool {
    path.split('/').any(is_git)
}

/// O caminho de `excluded`, relativo à raiz, que é `path` ou fica acima dele, separado por `/`, se
/// houver.
pub(crate) fn excluded_by(path: &str, excluded: &[PathBuf]) -> Option<String> {
    let parts: Vec<&str> = path.split('/').collect();
    excluded.iter().find_map(|excluded| {
        let prefix: Vec<&str> = excluded.iter().filter_map(|part| part.to_str()).collect();
        let inside = !prefix.is_empty()
            && prefix.len() <= parts.len()
            && parts
                .iter()
                .zip(&prefix)
                .all(|(part, excluded)| part.eq_ignore_ascii_case(excluded));
        inside.then(|| prefix.join("/"))
    })
}

/// O caminho, separado por `/`, como um disco que não diferencia maiúsculas o compara, para dois
/// caminhos assim colidirem em toda instância. Cada parte, pastas inclusive, passa pela
/// `to_lowercase` simples, sem normalização Unicode (NFC/NFD): o resultado depende só do texto,
/// nunca do disco.
pub(crate) fn folded(path: &str) -> String {
    path.to_lowercase()
}
