//! Os arquivos de credencial da pasta home (J16 e): uma lista fixa de arquivos e, de cada um, só
//! os campos de segredo, com o nome do campo como nome do valor. Os outros campos não entram.

use std::path::Path;

use serde_json::Value;

use super::sources::Parse;

/// Cada arquivo, pelo caminho a partir da pasta home, com a leitura dos campos dele.
pub const FILES: [(&str, Parse); 5] = [
    (".aws/credentials", aws),
    (".docker/config.json", docker),
    (".config/gh/hosts.yml", gh),
    (".npmrc", npmrc),
    (".netrc", netrc),
];

/// O `aws_secret_access_key` e o `aws_session_token` de todos os perfis.
fn aws(_: &Path, text: &str) -> Vec<(String, String)> {
    ini(text)
        .filter(|(key, _)| matches!(key.as_str(), "aws_secret_access_key" | "aws_session_token"))
        .collect()
}

/// O `auth` e o `identitytoken` de cada registro em `auths`. Um JSON que não se lê não dá nada.
fn docker(_: &Path, text: &str) -> Vec<(String, String)> {
    let Ok(config) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let registries = config.get("auths").and_then(Value::as_object);
    registries
        .into_iter()
        .flat_map(|registries| registries.values())
        .flat_map(|registry| {
            ["auth", "identitytoken"]
                .into_iter()
                .filter_map(move |field| {
                    let value = registry.get(field)?.as_str()?;
                    Some((field.to_owned(), value.to_owned()))
                })
        })
        .collect()
}

/// O `oauth_token` de cada host. Um YAML que não se lê não dá nada.
fn gh(_: &Path, text: &str) -> Vec<(String, String)> {
    let Ok(hosts) = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(text) else {
        return Vec::new();
    };
    hosts
        .as_mapping()
        .into_iter()
        .flat_map(|hosts| hosts.values())
        .filter_map(|host| {
            let token = host.get("oauth_token")?.as_str()?;
            Some(("oauth_token".to_owned(), token.to_owned()))
        })
        .collect()
}

/// Os `_authToken` e os `_password`, também nas linhas com escopo de registro, como
/// `//registry.npmjs.org/:_authToken`.
fn npmrc(_: &Path, text: &str) -> Vec<(String, String)> {
    ini(text)
        .filter_map(|(key, value)| {
            let field = key.rsplit(':').next()?;
            matches!(field, "_authToken" | "_password")
                .then(|| (field.to_owned(), unquoted(&value)))
        })
        .collect()
}

/// O `password` de cada máquina, e o da `default`. O corpo de um `macdef`, até a linha vazia, fica
/// de fora.
fn netrc(_: &Path, text: &str) -> Vec<(String, String)> {
    let mut tokens = Vec::new();
    let mut in_macro = false;
    for line in text.lines() {
        if in_macro {
            in_macro = !line.trim().is_empty();
            continue;
        }
        for token in line.split_whitespace() {
            if token.starts_with('#') {
                break;
            }
            if token == "macdef" {
                in_macro = true;
                break;
            }
            tokens.push(token);
        }
    }
    tokens
        .windows(2)
        .filter(|pair| pair[0] == "password")
        .map(|pair| ("password".to_owned(), pair[1].to_owned()))
        .collect()
}

/// Cada `chave = valor` de um arquivo INI, sem as seções, as linhas vazias e os comentários.
fn ini(text: &str) -> impl Iterator<Item = (String, String)> + '_ {
    text.lines().filter_map(|line| {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';', '[']) {
            return None;
        }
        let (key, value) = line.split_once('=')?;
        Some((key.trim().to_owned(), value.trim().to_owned()))
    })
}

/// O valor sem as aspas das pontas, quando ele vem entre aspas.
fn unquoted(value: &str) -> String {
    ['"', '\'']
        .into_iter()
        .find_map(|quote| value.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(value)
        .to_owned()
}
