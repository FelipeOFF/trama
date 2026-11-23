//! O `files/search`: a busca fuzzy de caminhos no checkout remoto, com o motor da Referência `@`
//! (J30, J32), sobre os arquivos que o `.gitignore` não ignora.

use trama_fuzzy::PathIndex;
use trama_remote_protocol::{Lookup, SEARCH_LIMIT, SearchMatch, SearchParams, SearchResult};

/// Os caminhos do índice que casam com a consulta e o que ela acha como `@x`.
pub fn search(index: &PathIndex, params: &SearchParams) -> SearchResult {
    let matches = index
        .search(&params.query, params.limit.unwrap_or(SEARCH_LIMIT))
        .into_iter()
        .map(|found| SearchMatch {
            path: found.path,
            score: found.score,
        })
        .collect();
    let lookup = match index.lookup(&params.query) {
        trama_fuzzy::Lookup::Found(path) => Lookup::Found { path },
        trama_fuzzy::Lookup::Ambiguous(paths) => Lookup::Ambiguous { paths },
        trama_fuzzy::Lookup::Missing => Lookup::Missing,
    };
    SearchResult { matches, lookup }
}
