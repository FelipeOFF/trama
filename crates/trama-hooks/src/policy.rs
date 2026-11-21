//! As settings que limitam os hooks `http`, como no Claude Code: o `allowedHttpHookUrls`, as URLs
//! que rodam, e o `httpHookAllowedEnvVars`, as variáveis que entram nos headers.
//!
//! Cada lista vale quando alguma fonte a define, e as listas das fontes se somam. Um padrão de URL
//! casa a URL inteira, com `*` no lugar de qualquer trecho, inclusive vazio. O esquema e o host
//! não diferenciam maiúsculas, e o ponto final de um host (`example.com.`) não conta, como no DNS.

use regex::Regex;

/// O que as settings deixam os hooks `http` fazer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HttpPolicy {
    /// Os padrões de URL que podem rodar; `None` deixa qualquer URL.
    urls: Option<Vec<String>>,
    /// As variáveis que os headers podem expandir; `None` deixa as do `allowedEnvVars` de cada
    /// hook.
    env_vars: Option<Vec<String>>,
}

impl HttpPolicy {
    /// Soma os padrões de URL de uma fonte. Uma lista vazia também define a lista: sem padrão de
    /// outra fonte, nenhum hook `http` roda.
    pub fn allow_urls(&mut self, patterns: impl IntoIterator<Item = String>) {
        self.urls.get_or_insert_default().extend(patterns);
    }

    /// Soma as variáveis de uma fonte. Uma lista vazia também define a lista: sem variável de
    /// outra fonte, os headers não expandem nenhuma.
    pub fn allow_env_vars(&mut self, names: impl IntoIterator<Item = String>) {
        self.env_vars.get_or_insert_default().extend(names);
    }

    /// Soma as listas que outra fonte define.
    pub fn include(&mut self, other: &Self) {
        if let Some(urls) = &other.urls {
            self.allow_urls(urls.iter().cloned());
        }
        if let Some(names) = &other.env_vars {
            self.allow_env_vars(names.iter().cloned());
        }
    }

    /// Se um hook `http` com esta URL pode rodar.
    pub fn allows_url(&self, url: &str) -> bool {
        let url = normalized(url);
        self.urls.as_ref().is_none_or(|patterns| {
            patterns
                .iter()
                .any(|pattern| matches(&normalized(pattern), &url))
        })
    }

    /// Se os headers podem expandir a variável, quando o hook a lista.
    pub fn allows_env_var(&self, name: &str) -> bool {
        self.env_vars
            .as_ref()
            .is_none_or(|names| names.iter().any(|allowed| allowed == name))
    }
}

/// Se o padrão, com `*` no lugar de qualquer trecho, casa o texto inteiro.
fn matches(pattern: &str, text: &str) -> bool {
    let parts: Vec<String> = pattern.split('*').map(regex::escape).collect();
    Regex::new(&format!("(?s)^{}$", parts.join(".*"))).is_ok_and(|regex| regex.is_match(text))
}

/// A URL com o esquema e o host em minúsculas e sem o ponto final do host. Um texto sem `://` fica
/// como está.
fn normalized(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let (user, place) = authority
        .rsplit_once('@')
        .map_or(("", authority), |(user, place)| (user, place));
    let at = if user.is_empty() { "" } else { "@" };
    let (host, port) = split_port(place);
    let host = host.strip_suffix('.').unwrap_or(host);
    format!(
        "{}://{user}{at}{}{port}{path}",
        scheme.to_ascii_lowercase(),
        host.to_ascii_lowercase()
    )
}

/// O host e a porta, com o `:`: `[::1]:8080` dá `[::1]` e `:8080`.
fn split_port(place: &str) -> (&str, &str) {
    let bracket = place.rfind(']').map_or(0, |index| index + 1);
    place[bracket..]
        .rfind(':')
        .map_or((place, ""), |colon| place.split_at(bracket + colon))
}
