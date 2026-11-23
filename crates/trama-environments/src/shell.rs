//! Os scripts POSIX que o transporte roda do lado de lá.

/// O texto entre aspas simples para o `sh`, com cada aspa simples fechada e reaberta.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r#"'"'"'"#))
}

/// O `sh -c` que roda o script no shell POSIX, qualquer que seja o shell de login de lá: o `ssh`
/// entrega o comando ao shell de login.
pub fn posix(script: &str) -> String {
    format!("sh -c {}", quote(script))
}
