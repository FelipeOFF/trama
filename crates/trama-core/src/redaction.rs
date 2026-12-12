//! A redação dos segredos (I51, J16 a J18).
//!
//! Cada valor com nome que pede redação vira `[redacted:NOME]` e cada trecho que um padrão de
//! token casa vira `[redacted:<tipo>]`, num passo só, no conteúdo da thread, que fica gravado e que
//! o modelo lê, no texto dos avisos de hook e nos avisos de mudança nas settings. Onde dois trechos
//! se sobrepõem, vale o que começa antes e, entre os que começam juntos, o mais longo; num empate,
//! o valor com nome vence o padrão, e o marcador diz o nome.
//!
//! Um valor com nome com menos de [`MIN_LENGTH`] caracteres não é redigido: trocá-lo apagaria da
//! thread palavras e números comuns, como `true` ou `3000`, que um `.env` importado traz. Os
//! padrões não dependem desse mínimo.

mod patterns;
mod restore;
mod stream;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock, Weak};

use serde_json::Value;

pub use patterns::{Allowed, InvalidAllowed, Pattern, PatternError, Rules, builtin_types};
pub use restore::{MAX_PLACEMENTS, Placement, Reading, Restorer, Unmatched, Unplaced, has_marker};
pub use stream::{ByteStream, Stream};

use crate::external::ExternalBlock;
use crate::{Attachment, ChangedSetting, ContentBlock, HookNotice, Reasoning, SettingsChange};
use crate::{CommentGroup, FileExcerpt};

/// O menor valor com nome, em caracteres, que a redação troca.
pub const MIN_LENGTH: usize = 8;

/// O que substitui um valor sem nome.
pub const REDACTED: &str = "[redacted]";

/// Quanto o redator incremental segura, no máximo, de um trecho que pode virar um token de padrão.
pub const TOKEN_HOLD: usize = 512;

/// O teto do bloco PEM no redator incremental, para um bloco de chave privada sem a linha `END`.
///
/// Passado o teto, o bloco sai como o marcador, e o resto dele é descartado até a linha `END`
/// (J53).
pub const PEM_HOLD: usize = 256 * 1024;

/// De onde vem um valor com nome. O `env:NOME` de `redaction.allow` libera os valores de todas as
/// fontes menos o cofre, que continua com o `secrets.<NOME>.redact`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    /// O cofre, com os valores que o 1Password e o ambiente deram aos segredos dele.
    Vault,
    /// As credenciais dos providers: as variáveis de credencial do ambiente e as chaves que o
    /// `trama auth login` guardou. Ficam sempre redigidas: nenhuma fonte desligada e nenhum
    /// `redaction.allow` as libera.
    Provider,
    /// Os `.env*` e o `mise.toml` do checkout.
    Checkout,
    /// As variáveis de ambiente do processo.
    Process,
    /// Os arquivos de credencial globais, como o `~/.aws/credentials`.
    CredentialFiles,
}

/// Os valores e as regras que a redação aplica, divididos entre os clones: quem grava a thread lê
/// o conjunto que o runtime mantém atualizado.
#[derive(Clone, Default)]
pub struct Redactions {
    state: Arc<RwLock<State>>,
    /// The live set a scoped set reads its values from; its rules stay out.
    live: Option<Arc<RwLock<State>>>,
}

#[derive(Default)]
struct State {
    /// O nome de cada valor, pelo valor, de cada fonte.
    sources: BTreeMap<Source, BTreeMap<String, Named>>,
    /// Os nomes de valores que o conjunto não tem, de cada fonte, como os segredos do cofre que o
    /// cliente remoto não recebe: não redigem nada, e só dizem de onde vem um marcador.
    names: BTreeMap<Source, BTreeSet<String>>,
    rules: Arc<Rules>,
    checkout: BTreeMap<String, Named>,
    scopes: Vec<Weak<RwLock<Self>>>,
    checkout_revision: u64,
}

/// O nome de um valor e o arquivo de onde ele veio, quando veio de um.
#[derive(Clone, PartialEq, Eq)]
struct Named {
    name: String,
    file: Option<PathBuf>,
}

/// De onde vem o que um marcador esconde, para o erro de um marcador sem correspondência dizer
/// como um comando obtém o valor sozinho (J51).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// Um valor com nome: a fonte e o arquivo de onde ele veio, quando veio de um.
    Named {
        source: Source,
        file: Option<PathBuf>,
    },
    /// Um trecho que um padrão de token achou.
    Pattern,
}

impl fmt::Debug for Redactions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Os valores são os segredos: só a quantidade aparece.
        f.debug_struct("Redactions")
            .field("values", &self.len())
            .finish_non_exhaustive()
    }
}

/// O texto redigido e o mapa de posições de cada trecho trocado, na ordem do texto. O mapa fica só
/// na memória e não carrega o valor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redacted {
    pub text: String,
    pub spans: Vec<Span>,
}

/// Um trecho redigido: o rótulo do marcador, o trecho no texto original e o do marcador no texto
/// redigido, em bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub label: Label,
    pub original: Range<usize>,
    pub redacted: Range<usize>,
}

/// O que o marcador diz.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Label {
    /// O nome do valor: `[redacted:NOME]`.
    Name(String),
    /// O tipo do padrão: `[redacted:<tipo>]`.
    Type(String),
}

impl Redactions {
    /// Um conjunto sem valores, com as regras padrão: os padrões embutidos redigem.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a scope with its own rules, the live vault, and the checkout values seen
    /// from this point through the life of the scope.
    #[must_use]
    pub fn scoped(&self) -> Self {
        let live = self.live.clone().unwrap_or_else(|| Arc::clone(&self.state));
        let mut root = live.write().unwrap_or_else(PoisonError::into_inner);
        let mut state = State::default();
        state
            .sources
            .insert(Source::Checkout, root.checkout.clone());
        let state = Arc::new(RwLock::new(state));
        root.scopes.retain(|scope| scope.strong_count() != 0);
        root.scopes.push(Arc::downgrade(&state));
        drop(root);
        Self {
            state,
            live: Some(live),
        }
    }

    /// Updates the checkout values for new scopes and adds them to scopes already in use.
    /// An active turn can still encounter a value it read before the file changed.
    pub fn update_scoped_checkout_files(
        &self,
        files: impl IntoIterator<Item = (PathBuf, Vec<(String, String)>)>,
    ) {
        let values = named_files(files);
        let scopes = {
            let mut state = self.write();
            if state.checkout == values {
                return;
            }
            state.checkout = values.clone();
            state.scopes.retain(|scope| scope.strong_count() != 0);
            state.scopes.clone()
        };
        for scope in scopes.into_iter().filter_map(|scope| scope.upgrade()) {
            let mut state = scope.write().unwrap_or_else(PoisonError::into_inner);
            state
                .sources
                .entry(Source::Checkout)
                .or_default()
                .extend(values.clone());
            state.checkout_revision = state.checkout_revision.wrapping_add(1);
        }
    }

    /// The guard of the live set, for a scoped set.
    fn live(&self) -> Option<std::sync::RwLockReadGuard<'_, State>> {
        self.live
            .as_ref()
            .map(|live| live.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Troca os valores do cofre pelos segredos dados, cada um como `(nome, valor)`.
    pub fn replace_vault(&self, secrets: impl IntoIterator<Item = (String, String)>) {
        self.replace_source(Source::Vault, secrets);
    }

    /// Troca os valores da fonte pelos dados, cada um como `(nome, valor)`, e deixa os das outras.
    pub fn replace_source(
        &self,
        source: Source,
        values: impl IntoIterator<Item = (String, String)>,
    ) {
        let values = values
            .into_iter()
            .filter(|(_, value)| long_enough(value))
            .map(|(name, value)| {
                let name = labeled(name);
                (value, Named { name, file: None })
            })
            .collect();
        self.write().sources.insert(source, values);
    }

    /// Como [`Redactions::replace_source`], com os valores de cada arquivo, que o conjunto
    /// lembra para dizer de onde o valor veio.
    pub fn replace_source_files(
        &self,
        source: Source,
        files: impl IntoIterator<Item = (PathBuf, Vec<(String, String)>)>,
    ) {
        self.write().sources.insert(source, named_files(files));
    }

    /// Troca os nomes sem valor da fonte pelos dados: o conjunto não redige nada com eles, mas
    /// sabe de onde vem o marcador de um deles, para o erro de um marcador sem correspondência
    /// dizer como um comando obtém o valor (J51). Um valor com o mesmo nome, de qualquer fonte,
    /// vence o nome sem valor.
    pub fn replace_names(&self, source: Source, names: impl IntoIterator<Item = String>) {
        self.write()
            .names
            .insert(source, names.into_iter().collect());
    }

    /// Acrescenta um segredo do cofre, como o valor que o 1Password resolveu na hora do uso.
    pub fn add_vault(&self, name: &str, value: &str) {
        if long_enough(value) {
            self.write()
                .sources
                .entry(Source::Vault)
                .or_default()
                .insert(
                    value.to_owned(),
                    Named {
                        name: name.to_owned(),
                        file: None,
                    },
                );
        }
    }

    /// Troca as regras: os padrões e o que deixa de ser redigido.
    pub fn set_rules(&self, rules: Rules) {
        self.write().rules = Arc::new(rules);
    }

    /// Quantos valores com nome o conjunto tem, somadas as fontes.
    pub fn len(&self) -> usize {
        let count = |state: &State| state.sources.values().map(BTreeMap::len).sum::<usize>();
        count(&self.read()) + self.live().as_deref().map_or(0, count)
    }

    /// Se o conjunto não tem valor com nome.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// O texto com cada valor trocado por `[redacted:NOME]` e cada trecho de padrão por
    /// `[redacted:<tipo>]`.
    pub fn text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        self.snapshot().text(text)
    }

    /// O texto redigido como em [`Redactions::text`], com o mapa de posições de cada trecho.
    pub fn redact(&self, text: &str) -> Redacted {
        let snapshot = self.snapshot();
        let (redacted, spans) = written(text, &snapshot.found(text));
        Redacted {
            text: redacted.into_owned(),
            spans,
        }
    }

    /// Um redator incremental com os valores e as regras de agora, para um texto que chega aos
    /// pedaços.
    pub fn stream(&self) -> Stream {
        Stream::new(self.snapshot(), self.live.as_ref().map(|_| self.clone()))
    }

    /// Como [`Redactions::stream`], para bytes que chegam aos pedaços, como a saída de um
    /// terminal.
    pub fn byte_stream(&self) -> ByteStream {
        ByteStream::new(self.stream())
    }

    /// O parcial de um texto que parou no meio, como o de um turno cancelado: redigido, com o
    /// começo de um valor que ficou no fim trocado pelo marcador dele.
    pub fn partial(&self, text: &str) -> String {
        let mut stream = self.stream();
        let mut out = stream.push(text);
        out.push_str(&stream.abort());
        out
    }

    /// A leitura redigida do texto como as tools de arquivo a usam: cada marcador que ela mostra,
    /// com o que ele esconde (J38).
    pub fn reading(&self, text: &str) -> Reading {
        Reading::new(text, &self.redact(text))
    }

    /// Como [`Redactions::origin`], com o arquivo de dentro de `root` na frente: num processo que
    /// redige com os `.env*` de mais de um checkout, a origem é o arquivo do checkout da edição
    /// quando ele tem um valor com esse nome.
    pub fn origin_in(&self, label: &str, root: &Path) -> Option<Origin> {
        let canonical = root.canonicalize().ok();
        let inside = |file: &Path| {
            file.starts_with(root)
                || canonical
                    .as_deref()
                    .is_some_and(|root| file.starts_with(root))
        };
        let state = self.read();
        let live = self.live();
        let near = state
            .sources
            .iter()
            .chain(live.iter().flat_map(|live| &live.sources))
            .find_map(|(source, values)| {
                values.values().find_map(|named| {
                    let file = named.file.as_deref()?;
                    (named.name == label && !state.rules.frees(*source, label) && inside(file))
                        .then(|| Origin::Named {
                            source: *source,
                            file: Some(file.to_path_buf()),
                        })
                })
            });
        drop(live);
        drop(state);
        near.or_else(|| self.origin(label))
    }

    /// De onde vem o que o marcador com o rótulo esconde agora: o valor com esse nome que redige,
    /// pela ordem das fontes, ou o padrão desse tipo que vale. `None` para um rótulo que o
    /// conjunto não conhece.
    pub fn origin(&self, label: &str) -> Option<Origin> {
        let state = self.read();
        let live = self.live();
        let mut named: Vec<(Source, &Named)> = state
            .sources
            .iter()
            .chain(live.iter().flat_map(|live| &live.sources))
            .flat_map(|(source, values)| values.values().map(move |named| (*source, named)))
            .filter(|(source, named)| named.name == label && !state.rules.frees(*source, label))
            .collect();
        // By the order of the sources, the live set's and this set's together.
        named.sort_by_key(|(source, _)| *source);
        if let Some((source, named)) = named.first() {
            return Some(Origin::Named {
                source: *source,
                file: named.file.clone(),
            });
        }
        let unvalued = state
            .names
            .iter()
            .chain(live.iter().flat_map(|live| &live.names))
            .find(|(source, names)| names.contains(label) && !state.rules.frees(**source, label));
        if let Some((source, _)) = unvalued {
            return Some(Origin::Named {
                source: *source,
                file: None,
            });
        }
        state
            .rules
            .active()
            .any(|pattern| pattern.kind() == label)
            .then_some(Origin::Pattern)
    }

    /// O JSON com os valores trocados em cada texto. Os nomes dos campos ficam.
    pub fn value(&self, value: Value) -> Value {
        self.snapshot().value(value).0
    }

    /// O aviso de hook com os valores trocados no hook, no que o matcher viu e no texto.
    pub fn hook_notice(&self, notice: HookNotice) -> HookNotice {
        self.snapshot().hook_notice(notice)
    }

    /// O aviso de mudança nas settings com os valores trocados nos valores novos.
    pub fn settings_change(&self, change: SettingsChange) -> SettingsChange {
        self.snapshot().settings_change(change)
    }

    /// Os blocos com os valores trocados no texto, no raciocínio sem assinatura, no input das
    /// tool calls, nos resultados, no conteúdo externo e nos avisos. O raciocínio assinado
    /// ou cifrado fica como veio: o provider recusa um raciocínio mudado.
    pub fn blocks(&self, blocks: Vec<ContentBlock>) -> Vec<ContentBlock> {
        let snapshot = self.snapshot();
        if snapshot.is_empty() {
            return blocks;
        }
        blocks
            .into_iter()
            .map(|block| snapshot.block(block))
            .collect()
    }

    /// A mesma redação para os comentários em rascunho e os que já vão ao agente.
    pub fn comment_groups(&self, groups: &mut [CommentGroup]) {
        self.snapshot().comment_groups(groups);
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, State> {
        self.state.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, State> {
        self.state.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Uma cópia dos valores que redigem e das regras, para a troca não segurar o conjunto
    /// enquanto anda pelo texto. Um valor de uma fonte desligada, ou fora do cofre com o nome
    /// liberado, fica de fora.
    fn snapshot(&self) -> Snapshot {
        let state = self.read();
        self.snapshot_with(&state, Arc::clone(&state.rules))
    }

    fn updated_checkout(&self, snapshot: &Snapshot) -> Option<Snapshot> {
        let state = self.read();
        (state.checkout_revision != snapshot.checkout_revision)
            .then(|| self.snapshot_with(&state, Arc::clone(&snapshot.rules)))
    }

    fn snapshot_with(&self, state: &State, rules: Arc<Rules>) -> Snapshot {
        let live = self.live();
        let mut entries: Vec<(Source, (&String, &Named))> = live
            .iter()
            .flat_map(|live| &live.sources)
            .chain(&state.sources)
            .flat_map(|(source, values)| values.iter().map(move |entry| (*source, entry)))
            .filter(|(source, (_, named))| !rules.frees(*source, &named.name))
            .collect();
        // By the order of the sources, so a value in more than one names the same marker however
        // the sets split them.
        entries.sort_by_key(|(source, _)| *source);
        let values: Vec<(String, String)> = entries
            .into_iter()
            .map(|(_, (value, named))| (value.clone(), named.name.clone()))
            .collect();
        Snapshot {
            values,
            rules,
            checkout_revision: state.checkout_revision,
        }
    }
}

fn named_files(
    files: impl IntoIterator<Item = (PathBuf, Vec<(String, String)>)>,
) -> BTreeMap<String, Named> {
    files
        .into_iter()
        .flat_map(|(file, values)| {
            values.into_iter().map(move |(name, value)| {
                let (name, file) = (labeled(name), Some(file.clone()));
                (value, Named { name, file })
            })
        })
        .filter(|(value, _)| long_enough(value))
        .collect()
}

/// O nome como rótulo de um marcador, que não tem espaço nem colchete: uma chave como `"API KEY"`
/// do `[env]` do `mise.toml` vira `API_KEY`, para o marcador que ela dá voltar ao valor.
fn labeled(name: String) -> String {
    if name.contains(|c: char| c.is_whitespace() || c == '[' || c == ']') {
        name.replace(|c: char| c.is_whitespace() || c == '[' || c == ']', "_")
    } else {
        name
    }
}

fn long_enough(value: &str) -> bool {
    value.chars().count() >= MIN_LENGTH
}

/// Os valores sem nome que a redação troca por [`REDACTED`], como as credenciais dos providers.
///
/// Só os valores literais de pelo menos [`MIN_LENGTH`] caracteres entram, sem os padrões. Ao
/// contrário de [`Redactions`], cada cópia guarda os próprios valores.
#[derive(Clone, Default)]
pub struct Unnamed {
    values: Vec<String>,
}

impl fmt::Debug for Unnamed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Os valores são os segredos: só a quantidade aparece.
        f.debug_struct("Unnamed")
            .field("values", &self.values.len())
            .finish()
    }
}

impl Extend<String> for Unnamed {
    fn extend<I: IntoIterator<Item = String>>(&mut self, values: I) {
        self.values
            .extend(values.into_iter().filter(|value| long_enough(value)));
    }
}

impl Unnamed {
    /// Quantos valores o conjunto troca.
    pub const fn len(&self) -> usize {
        self.values.len()
    }

    /// Se o conjunto não troca nada.
    pub const fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// O texto com cada valor do conjunto trocado por [`REDACTED`].
    pub fn text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let found = literals(
            text,
            self.values
                .iter()
                .map(|value| (value.as_str(), Marker::Unnamed)),
        );
        written(text, &ordered(found)).0
    }
}

/// O que um trecho achado vira.
#[derive(Clone, Copy)]
enum Marker<'a> {
    Name(&'a str),
    Type(&'a str),
    Unnamed,
}

/// Um trecho achado: o começo, o fim e o marcador.
type Found<'a> = (usize, usize, Marker<'a>);

/// Cada ocorrência de cada valor literal no texto.
fn literals<'v>(text: &str, values: impl Iterator<Item = (&'v str, Marker<'v>)>) -> Vec<Found<'v>> {
    values
        .flat_map(|(value, marker)| {
            text.match_indices(value)
                .map(move |(start, _)| (start, start + value.len(), marker))
        })
        .collect()
}

/// Os trechos na ordem em que a troca os considera: pelo começo e, entre os que começam juntos,
/// do mais longo para o mais curto. A ordenação é estável, então num empate vale o que veio
/// antes: os valores com nome antes dos padrões, e os padrões na ordem de conferência.
fn ordered(mut found: Vec<Found<'_>>) -> Vec<Found<'_>> {
    found.sort_by_key(|&(start, end, _)| (start, std::cmp::Reverse(end)));
    found
}

/// O texto com os trechos trocados pelos marcadores, pulando os que começam dentro de um trecho já
/// trocado, e o mapa de posições dos trechos com rótulo.
fn written<'t>(text: &'t str, found: &[Found<'_>]) -> (Cow<'t, str>, Vec<Span>) {
    write(text, &selected(found.to_vec()))
}

/// Os trechos que a troca usa, na ordem: sem os que começam dentro de um trecho anterior.
fn selected(found: Vec<Found<'_>>) -> Vec<Found<'_>> {
    let mut cursor = 0;
    found
        .into_iter()
        .filter(|&(start, end, _)| {
            let kept = start >= cursor;
            if kept {
                cursor = end;
            }
            kept
        })
        .collect()
}

/// O texto com os trechos, que não se sobrepõem, trocados pelos marcadores, e o mapa de posições
/// dos trechos com rótulo.
fn write<'t>(text: &'t str, found: &[Found<'_>]) -> (Cow<'t, str>, Vec<Span>) {
    if found.is_empty() {
        return (Cow::Borrowed(text), Vec::new());
    }
    let mut redacted = String::with_capacity(text.len());
    let mut spans = Vec::new();
    let mut cursor = 0;
    for &(start, end, marker) in found {
        redacted.push_str(&text[cursor..start]);
        let at = redacted.len();
        let label = match marker {
            Marker::Name(name) => Some(Label::Name(name.to_owned())),
            Marker::Type(kind) => Some(Label::Type(kind.to_owned())),
            Marker::Unnamed => None,
        };
        match marker {
            Marker::Name(label) | Marker::Type(label) => {
                redacted.push_str("[redacted:");
                redacted.push_str(label);
                redacted.push(']');
            }
            Marker::Unnamed => redacted.push_str(REDACTED),
        }
        if let Some(label) = label {
            spans.push(Span {
                label,
                original: start..end,
                redacted: at..redacted.len(),
            });
        }
        cursor = end;
    }
    redacted.push_str(&text[cursor..]);
    (Cow::Owned(redacted), spans)
}

fn redacted_offset(offset: usize, spans: &[Span], is_end: bool) -> usize {
    let Some(span) = spans.iter().rfind(|span| span.original.start <= offset) else {
        return offset;
    };
    if offset >= span.original.end {
        span.redacted.end + (offset - span.original.end)
    } else if is_end && offset > span.original.start {
        span.redacted.end
    } else {
        span.redacted.start
    }
}

/// Os valores do conjunto num instante, cada um com o nome do segredo, e as regras.
struct Snapshot {
    values: Vec<(String, String)>,
    rules: Arc<Rules>,
    checkout_revision: u64,
}

impl Snapshot {
    fn is_empty(&self) -> bool {
        self.values.is_empty() && self.rules.is_empty()
    }

    /// O comprimento, em bytes, do maior valor com nome.
    fn longest(&self) -> usize {
        self.values
            .iter()
            .map(|(value, _)| value.len())
            .max()
            .unwrap_or(0)
    }

    /// Os trechos do texto que a troca considera, na ordem dela.
    fn found<'s>(&'s self, text: &str) -> Vec<Found<'s>> {
        let values = self
            .values
            .iter()
            .map(|(value, name)| (value.as_str(), Marker::Name(name.as_str())));
        let mut found = literals(text, values);
        for pattern in self.rules.active() {
            let marker = Marker::Type(pattern.kind());
            found.extend(pattern.find(text).map(|(start, end)| (start, end, marker)));
        }
        ordered(found)
    }

    fn text<'t>(&self, text: &'t str) -> Cow<'t, str> {
        written(text, &self.found(text)).0
    }

    fn owned(&self, text: String) -> String {
        match self.text(&text) {
            Cow::Owned(redacted) => redacted,
            Cow::Borrowed(_) => text,
        }
    }

    fn comment_groups(&self, groups: &mut [CommentGroup]) {
        for group in groups {
            group.before = self.owned(std::mem::take(&mut group.before));
            group.after = self.owned(std::mem::take(&mut group.after));
            for comment in &mut group.comments {
                comment.text = self.owned(std::mem::take(&mut comment.text));
            }
            let quote = group
                .file
                .as_mut()
                .and_then(|excerpt| self.redact_excerpt(excerpt));
            if let Some(mut quote) = quote {
                if group.quote.ends_with('\n') {
                    quote.push('\n');
                }
                group.quote = quote;
            } else {
                group.quote = self.owned(std::mem::take(&mut group.quote));
            }
        }
    }

    fn redact_excerpt(&self, excerpt: &mut FileExcerpt) -> Option<String> {
        let raw = excerpt
            .lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let found = selected(self.found(&raw));
        if found.is_empty() {
            return None;
        }
        let ranges: Vec<_> = excerpt
            .lines
            .iter()
            .map(|line| excerpt.selection_on(line))
            .collect();
        let mut offset = 0;
        let mut quote = Vec::new();
        for (line, range) in excerpt.lines.iter_mut().zip(ranges) {
            let end = offset + line.text.len();
            let first = found.partition_point(|&(_, end, _)| end <= offset);
            let overlaps: Vec<_> = found[first..]
                .iter()
                .take_while(|&&(start, _, _)| start < end)
                .map(|&(start, finish, marker)| {
                    (
                        start.saturating_sub(offset),
                        finish.min(end) - offset,
                        marker,
                    )
                })
                .filter(|&(start, end, _)| start < end)
                .collect();
            let (text, spans) = write(&line.text, &overlaps);
            if let Some(range) = range {
                let start = redacted_offset(range.start, &spans, false);
                let end = redacted_offset(range.end, &spans, !range.is_empty());
                let selection = start..end;
                quote.push(text.get(selection.clone()).unwrap_or_default().to_owned());
                line.model_selection = Some(selection);
            }
            if let Cow::Owned(text) = text {
                line.text = text;
            }
            offset = end + 1;
        }
        Some(quote.join("\n"))
    }

    fn block(&self, block: ContentBlock) -> ContentBlock {
        match block {
            ContentBlock::Text { text } => ContentBlock::Text {
                text: self.owned(text),
            },
            ContentBlock::Thinking(Reasoning::Plain { thinking }) => {
                ContentBlock::Thinking(Reasoning::Plain {
                    thinking: self.owned(thinking),
                })
            }
            ContentBlock::ToolUse { id, name, input } => ContentBlock::ToolUse {
                id,
                name,
                input: self.value(input).0,
            },
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => ContentBlock::ToolResult {
                tool_use_id,
                content: self.owned(content),
                is_error,
            },
            ContentBlock::External(external) => self.external(external),
            ContentBlock::Hook(notice) => ContentBlock::Hook(self.hook_notice(notice)),
            ContentBlock::Settings(change) => ContentBlock::Settings(self.settings_change(change)),
            ContentBlock::Attachment(attachment) => ContentBlock::Attachment(Attachment {
                text: self.owned(attachment.text),
                name: self.owned(attachment.name),
                id: attachment.id,
            }),
            ContentBlock::Comments(mut comments) => {
                self.comment_groups(&mut comments.groups);
                ContentBlock::Comments(comments)
            }
            // O evento de cache só tem nomes de tools e de seções, hashes e contagens.
            kept @ (ContentBlock::Thinking(_)
            | ContentBlock::Cache(_)
            | ContentBlock::Machine(_)
            | ContentBlock::Image(_)) => kept,
        }
    }

    /// O bloco externo redigido: a saída de um terminal nos bytes dela, e não no base64 em que
    /// fica gravada, e o resto em cada texto do JSON. Um bloco cujo JSON redigido não volta ao
    /// tipo, como um marcador numa tag, vira só o marcador: nunca vai como veio.
    fn external(&self, external: ExternalBlock) -> ContentBlock {
        let external = match external {
            ExternalBlock::Terminal(mut terminal) => {
                if let Cow::Owned(redacted) = self.text(&String::from_utf8_lossy(&terminal.output))
                {
                    terminal.output = redacted.into_bytes();
                }
                ExternalBlock::Terminal(terminal)
            }
            other => other,
        };
        let Ok(value) = serde_json::to_value(&external) else {
            return ContentBlock::Text {
                text: REDACTED.to_owned(),
            };
        };
        let (value, changed) = self.value(value);
        if !changed {
            return ContentBlock::External(external);
        }
        serde_json::from_value(value).map_or_else(
            |_| ContentBlock::Text {
                text: REDACTED.to_owned(),
            },
            ContentBlock::External,
        )
    }

    fn hook_notice(&self, notice: HookNotice) -> HookNotice {
        HookNotice {
            subject: notice.subject.map(|subject| self.owned(subject)),
            hook: self.owned(notice.hook),
            text: self.owned(notice.text),
            ..notice
        }
    }

    fn settings_change(&self, change: SettingsChange) -> SettingsChange {
        let keys = change
            .keys
            .into_iter()
            .map(|changed| ChangedSetting {
                value: changed.value.map(|value| self.value(value).0),
                ..changed
            })
            .collect();
        SettingsChange { keys, ..change }
    }

    /// O JSON com os valores trocados em cada texto, e se algum mudou. Os nomes dos campos ficam.
    fn value(&self, value: Value) -> (Value, bool) {
        match value {
            Value::String(text) => match self.text(&text) {
                Cow::Owned(redacted) => (Value::String(redacted), true),
                Cow::Borrowed(_) => (Value::String(text), false),
            },
            Value::Array(items) => {
                let mut changed = false;
                let items = items
                    .into_iter()
                    .map(|item| {
                        let (item, item_changed) = self.value(item);
                        changed |= item_changed;
                        item
                    })
                    .collect();
                (Value::Array(items), changed)
            }
            Value::Object(members) => {
                let mut changed = false;
                let members = members
                    .into_iter()
                    .map(|(name, member)| {
                        let (member, member_changed) = self.value(member);
                        changed |= member_changed;
                        (name, member)
                    })
                    .collect();
                (Value::Object(members), changed)
            }
            other => (other, false),
        }
    }
}

#[cfg(test)]
#[path = "redaction_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "redaction_pattern_tests.rs"]
mod pattern_tests;

#[cfg(test)]
#[path = "redaction_stream_tests.rs"]
mod stream_tests;
