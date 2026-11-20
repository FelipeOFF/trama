//! O limite dos textos de um hook (§4.2 de `docs/research/m4b-claude-code-hooks.md`).
//!
//! O `additionalContext`, o `systemMessage` e o stdout em texto puro têm até
//! [`TEXT_LIMIT`] caracteres cada. Acima disso, o texto inteiro vai para um arquivo na pasta da
//! sessão, e no lugar dele fica o caminho com os primeiros [`PREVIEW`] caracteres. Sem pasta, ou
//! sem conseguir gravar, o texto é cortado no limite.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use trama_core::HookEvent;

/// Quantos caracteres cada texto de um hook tem, no máximo.
pub const TEXT_LIMIT: usize = 10_000;

/// Quantos caracteres do começo do texto ficam no lugar de um texto grande demais.
pub const PREVIEW: usize = 2_000;

/// Os arquivos gravados por este processo, para cada um ter um nome próprio.
static SAVED: AtomicU64 = AtomicU64::new(0);

/// O texto dentro do limite: ele mesmo, ou o caminho do arquivo com o texto inteiro e uma prévia.
pub fn limited(text: &str, event: HookEvent, outputs: Option<&Path>) -> String {
    let length = text.chars().count();
    if length <= TEXT_LIMIT {
        return text.to_owned();
    }
    let Some(path) = outputs.and_then(|dir| save(text, event, dir)) else {
        return truncated(text);
    };
    let preview: String = text.chars().take(PREVIEW).collect();
    let mut shown = String::new();
    let _ = write!(
        shown,
        "Hook output too large ({length} characters). Full output saved to: {}\n\nPreview \
         (first {PREVIEW} characters):\n{preview}",
        path.display()
    );
    shown
}

/// O texto cortado no limite, com a nota do corte.
pub fn truncated(text: &str) -> String {
    let length = text.chars().count();
    if length <= TEXT_LIMIT {
        return text.to_owned();
    }
    let kept: String = text.chars().take(TEXT_LIMIT).collect();
    format!("{kept}\n[truncated: {length} characters]")
}

fn save(text: &str, event: HookEvent, dir: &Path) -> Option<std::path::PathBuf> {
    std::fs::create_dir_all(dir).ok()?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or_default();
    let count = SAVED.fetch_add(1, Ordering::Relaxed);
    let path = dir.join(format!(
        "hook-{event}-{stamp}-{}-{count}.txt",
        std::process::id()
    ));
    std::fs::write(&path, text).ok()?;
    Some(path)
}
