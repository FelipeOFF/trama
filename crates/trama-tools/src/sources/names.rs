//! Quando o nome de uma variável é de segredo (J16 c, d): separado em palavras, ele tem uma das
//! palavras da `is_secret_name` da referência.

/// As palavras de um nome de segredo, em minúsculas, no singular e no plural da referência.
const SECRET_WORDS: [&str; 14] = [
    "key",
    "keys",
    "token",
    "tokens",
    "secret",
    "secrets",
    "password",
    "passwd",
    "auth",
    "authorization",
    "credential",
    "credentials",
    "private",
    "access",
];

/// Se o nome, separado em palavras (`snake_case`, `kebab-case` ou `camelCase`, sem diferenciar
/// maiúsculas), tem uma palavra de segredo: `GITHUB_TOKEN` e `dbPassword` têm; `PORT` e
/// `NODE_ENV` não.
pub fn is_secret_name(name: &str) -> bool {
    words(name).any(|word| SECRET_WORDS.contains(&word.to_lowercase().as_str()))
}

/// As palavras do nome: os trechos de letras e dígitos, partidos onde uma maiúscula começa uma
/// palavra, como em `apiKey` e em `APIKey`.
fn words(name: &str) -> impl Iterator<Item = &str> {
    name.split(|character: char| !character.is_alphanumeric())
        .flat_map(camel_words)
        .filter(|word| !word.is_empty())
}

fn camel_words(run: &str) -> Vec<&str> {
    let characters: Vec<(usize, char)> = run.char_indices().collect();
    let mut words = Vec::new();
    let mut start = 0;
    for (position, &(index, character)) in characters.iter().enumerate().skip(1) {
        let previous = characters[position - 1].1;
        let next = characters.get(position + 1).map(|&(_, next)| next);
        let starts_word = character.is_uppercase()
            && (previous.is_lowercase()
                || previous.is_numeric()
                || (previous.is_uppercase() && next.is_some_and(char::is_lowercase)));
        if starts_word {
            words.push(&run[start..index]);
            start = index;
        }
    }
    words.push(&run[start..]);
    words
}
