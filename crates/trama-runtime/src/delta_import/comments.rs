//! Os comentários do Delta como comentários do Trama (#193, L130).
//!
//! O `comment_set` do `thread data` guarda cada comentário com o alvo no `buffer` da thread, o
//! texto no `buffer` próprio do conjunto, o autor e o horário. Uma cadeia é o conjunto dos
//! comentários com o mesmo alvo, e as respostas do agente também são comentários dela, os que o
//! `agent_comment_replies` aponta. O `comment_deliveries` diz onde cada comentário foi entregue
//! ao agente.
//!
//! No Trama, a mensagem da pessoa que entregou os comentários guarda o grupo da cadeia
//! ([`trama_core::Comments`]), preso à mensagem e ao trecho comentados. Cada entrega da cadeia
//! vira um grupo com a cadeia até ela, como o Trama reentrega uma cadeia que continua, e a última
//! leva também as respostas do agente depois dela. Um comentário sobre um arquivo (`Diff`), cujo
//! alvo não cai num texto importado, que fica no texto de uma resposta do agente a outro
//! comentário ou que nunca foi entregue fica de fora.
//!
//! O alvo é um fragmento do CRDT do Delta, que o `thread data` não resolve. Quando as âncoras
//! resolvidas do `data` não o alcançam ([`super::anchors`]), o trecho sai do `<quote>` que a
//! mensagem da pessoa entregou ao agente com o comentário, como o `show --format full` imprime.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use trama_core::comment::surrounding;
use trama_core::{AGENT_AUTHOR, CommentEntry, CommentGroup, MessageId, Role, Timestamp};
use trama_db::ImportedAddition;

use super::convert::Span;
use super::formats::{SegmentValue, ThreadData};

/// O autor de um comentário da pessoa quando o Delta não diz o nome.
pub const UNKNOWN_AUTHOR: &str = "Delta";

/// Os grupos de comentários que entram e os comentários que ficam de fora, pelo motivo.
#[derive(Debug, Default)]
pub(super) struct CommentAdditions {
    pub additions: Vec<ImportedAddition>,
    pub left_out: CommentsLeft,
}

/// Os comentários de uma thread que ficam de fora, pelo motivo (#195), como as imagens
/// ([`super::ImagesLeft`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CommentsLeft {
    /// Sobre um arquivo (alvo `Diff`), que o Trama só prende a um trecho de mensagem.
    pub file: usize,
    /// Sobre o transcript, sem o trecho num texto importado.
    pub unresolved: usize,
    /// Sobre o texto de uma resposta do agente a outro comentário (`<comment-reply>`), que o Trama
    /// mostra na cadeia daquele comentário, e não no texto da mensagem.
    pub in_reply: usize,
    /// Pendentes ou nunca entregues ao agente por uma mensagem da pessoa.
    pub undelivered: usize,
    /// Que o `thread data` não traz inteiros: sem id, texto ou alvo.
    pub unreadable: usize,
}

impl CommentsLeft {
    /// Quantos ficam de fora.
    pub const fn total(&self) -> usize {
        self.file + self.unresolved + self.in_reply + self.undelivered + self.unreadable
    }

    pub const fn is_empty(&self) -> bool {
        self.total() == 0
    }

    /// Soma os de `other`.
    pub const fn add(&mut self, other: &Self) {
        self.file += other.file;
        self.unresolved += other.unresolved;
        self.in_reply += other.in_reply;
        self.undelivered += other.undelivered;
        self.unreadable += other.unreadable;
    }

    /// Cada motivo numa frase para a pessoa.
    pub fn describe(&self) -> Vec<String> {
        [
            (self.file, "de arquivo"),
            (self.unresolved, "sem o trecho no transcript"),
            (
                self.in_reply,
                "sobre a resposta do agente a outro comentário",
            ),
            (self.undelivered, "não entregue(s) ao agente"),
            (self.unreadable, "que o Delta não exportou inteiro(s)"),
        ]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, why)| format!("{count} comentário(s) {why}"))
        .collect()
    }

    /// Os motivos em JSON.
    pub fn json(&self) -> Value {
        serde_json::json!({
            "total": self.total(),
            "file": self.file,
            "unresolved": self.unresolved,
            "in_reply": self.in_reply,
            "undelivered": self.undelivered,
            "unreadable": self.unreadable,
        })
    }
}

/// Se o comentário é sobre um arquivo: o alvo é um `Diff`.
fn on_file(entry: &Value) -> bool {
    let Some(target) = entry.get("value").and_then(|value| value.get("target")) else {
        return false;
    };
    [Some(target), target.get("start"), target.get("end")]
        .into_iter()
        .flatten()
        .any(|anchor| anchor.get("$variant").and_then(Value::as_str) == Some("Diff"))
}

/// Um comentário do `comment_set`.
#[derive(Debug, Clone)]
struct DeltaComment {
    id: String,
    /// O alvo como veio, que identifica a cadeia.
    target: String,
    target_range: Option<(usize, usize)>,
    text: String,
    author: String,
    agent: bool,
    created_at: Option<i64>,
    /// Onde o comentário foi entregue no `buffer`.
    delivered_at: Option<usize>,
}

impl DeltaComment {
    fn entry(&self) -> CommentEntry {
        let from = if self.agent {
            AGENT_AUTHOR
        } else {
            &self.author
        };
        let entry = CommentEntry::new(from, self.text.clone());
        match self.created_at {
            Some(at) => entry.at(Timestamp::from_millis(at)),
            None => entry,
        }
    }
}

/// Os grupos de comentários da thread, presos aos segmentos dos `spans`.
pub(super) fn additions(
    data: &ThreadData,
    spans: &[Span],
    deliveries: &BTreeMap<String, usize>,
) -> CommentAdditions {
    let mut result = CommentAdditions::default();
    let Some(set) = &data.comment_set else {
        return result;
    };
    let names = Names::of(data);
    let mut comments = Vec::with_capacity(set.comments.len());
    for entry in &set.comments {
        if on_file(entry) {
            result.left_out.file += 1;
            continue;
        }
        match parse(entry, data, &set.buffer, &names, deliveries) {
            Some(comment) => comments.push(comment),
            None => result.left_out.unreadable += 1,
        }
    }
    let mut chains: Vec<Vec<DeltaComment>> = Vec::new();
    let mut by_target: BTreeMap<String, usize> = BTreeMap::new();
    for comment in comments {
        let index = *by_target.entry(comment.target.clone()).or_insert_with(|| {
            chains.push(Vec::new());
            chains.len() - 1
        });
        chains[index].push(comment);
    }
    for chain in &mut chains {
        let original = chain.len();
        chain.retain(|comment| {
            comment.agent
                || comment
                    .delivered_at
                    .and_then(|at| deliverer(spans, at))
                    .is_some()
        });
        result.left_out.undelivered += original - chain.len();
        chain.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
    }
    let quotes = delivered_quotes(data, &chains);
    for (chain, quotes) in chains.iter().zip(&quotes) {
        if chain.iter().all(|comment| comment.agent) {
            result.left_out.undelivered += chain.len();
            continue;
        }
        match chain_groups(data, spans, chain, quotes) {
            Ok(groups) => {
                let entered: usize = groups.iter().map(|(_, count)| count).sum();
                // Without a person's comment delivered, the agent's replies never reached it.
                result.left_out.undelivered += chain.len() - entered;
                result
                    .additions
                    .extend(groups.into_iter().map(|(group, _)| group));
            }
            Err(Unplaced::Unresolved) => result.left_out.unresolved += chain.len(),
            Err(Unplaced::InReply) => result.left_out.in_reply += chain.len(),
        }
    }
    result
}

/// Os grupos de uma cadeia, um por mensagem da pessoa que entregou comentários dela, e quantos
/// comentários entram com cada um, ou por que o trecho não entra.
fn chain_groups(
    data: &ThreadData,
    spans: &[Span],
    chain: &[DeltaComment],
    quotes: &[DeliveredQuote],
) -> Result<Vec<(ImportedAddition, usize)>, Unplaced> {
    // The person's comments by the message that delivered them, in the order of the transcript.
    let mut delivered: BTreeMap<usize, (&Span, usize)> = BTreeMap::new();
    for (index, comment) in chain.iter().enumerate() {
        if comment.agent {
            continue;
        }
        let Some(span) = comment.delivered_at.and_then(|at| deliverer(spans, at)) else {
            continue;
        };
        let last = delivered.entry(span.start).or_insert((span, index));
        last.1 = last.1.max(index);
    }
    let (&first_delivery, _) = delivered.first_key_value().ok_or(Unplaced::Unresolved)?;
    let Passage {
        span,
        quote,
        text,
        offset,
    } = passage(data, spans, chain, quotes, first_delivery)?;
    let (before, after) = surrounding(text, offset..offset + quote.len());
    let count = delivered.len();
    let mut included = 0;
    let mut groups = Vec::with_capacity(count);
    for (position, (deliverer, last)) in delivered.into_values().enumerate() {
        let end = if position + 1 == count {
            chain.len()
        } else {
            (last + 1).max(included)
        };
        if end == included {
            continue;
        }
        let group = CommentGroup {
            id: None,
            message: MessageId::new(),
            offset,
            before: before.clone(),
            quote: quote.to_owned(),
            after: after.clone(),
            comments: chain[..end].iter().map(DeltaComment::entry).collect(),
            file: None,
        };
        groups.push((
            ImportedAddition::Comments {
                key: format!("comment:{}", chain[last].id),
                segment: deliverer.key.clone(),
                target: span.key.clone(),
                target_role: span.role,
                group,
                comments: end - included,
            },
            end - included,
        ));
        included = end;
    }
    Ok(groups)
}

/// O trecho comentado de uma cadeia: o segmento que o contém, a citação, o texto do segmento como
/// o transcript mostra e onde a citação começa nele.
struct Passage<'a> {
    span: &'a Span,
    quote: &'a str,
    text: &'a str,
    offset: usize,
}

/// O trecho da cadeia: o das âncoras do alvo, quando elas se resolvem, ou o `<quote>` que a
/// mensagem da pessoa entregou com um comentário da cadeia.
///
/// O alvo do Delta é um fragmento do CRDT. Quando nenhuma âncora resolvida alcança a inserção
/// dele, como nas threads do Claude Agent, o trecho é a última ocorrência do `<context>` no
/// `buffer` antes da primeira entrega da cadeia e da mensagem que forneceu a citação, num texto
/// importado e fora das respostas do agente.
fn passage<'a>(
    data: &'a ThreadData,
    spans: &'a [Span],
    chain: &[DeltaComment],
    quotes: &[DeliveredQuote],
    first_delivery: usize,
) -> Result<Passage<'a>, Unplaced> {
    if let Some((from, to)) = chain.first().and_then(|comment| comment.target_range) {
        return landing(data, spans, from, to);
    }
    let mut why = Unplaced::Unresolved;
    for delivered in quotes
        .iter()
        .filter(|delivered| !delivered.text.quote.is_empty())
    {
        match quoted_passage(data, spans, delivered, first_delivery) {
            Ok(passage) => return Ok(passage),
            Err(Unplaced::InReply) => why = Unplaced::InReply,
            Err(Unplaced::Unresolved) => {}
        }
    }
    Err(why)
}

fn quoted_passage<'a>(
    data: &'a ThreadData,
    spans: &'a [Span],
    delivered: &DeliveredQuote,
    first_delivery: usize,
) -> Result<Passage<'a>, Unplaced> {
    let QuoteText {
        before,
        quote,
        after,
    } = &delivered.text;
    let context = format!("{before}{quote}{after}");
    let (last, _) = context
        .char_indices()
        .next_back()
        .ok_or(Unplaced::Unresolved)?;
    let mut earlier = data
        .buffer
        .get(..first_delivery.min(delivered.message_start))
        .ok_or(Unplaced::Unresolved)?;
    let mut why = Unplaced::Unresolved;
    while let Some(at) = earlier.rfind(&context) {
        let from = at + before.len();
        match landing(data, spans, from, from + quote.len()) {
            Ok(passage) => return Ok(passage),
            Err(Unplaced::InReply) => why = Unplaced::InReply,
            Err(Unplaced::Unresolved) => {}
        }
        // Drop the last character of this occurrence and keep overlapping candidates.
        earlier = &earlier[..at + last];
    }
    Err(why)
}

/// Por que o trecho de uma cadeia não entra.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unplaced {
    /// O trecho não está num texto importado, ou a cadeia não diz qual é.
    Unresolved,
    /// O trecho fica no texto de uma resposta do agente a um comentário.
    InReply,
}

/// O trecho `[from, to)` do `buffer` num segmento importado, fora das respostas do agente a
/// comentários.
fn landing<'a>(
    data: &'a ThreadData,
    spans: &'a [Span],
    from: usize,
    to: usize,
) -> Result<Passage<'a>, Unplaced> {
    let quote = data
        .buffer
        .get(from..to)
        .filter(|quote| !quote.is_empty())
        .ok_or(Unplaced::Unresolved)?;
    let index = spans.partition_point(|span| span.start <= from);
    let span = spans[..index]
        .last()
        .filter(|span| span.holds(from, to))
        .ok_or(Unplaced::Unresolved)?;
    let (text, offset) = span.comment_text(from - span.start, quote.len())?;
    Ok(Passage {
        span,
        quote,
        text,
        offset,
    })
}

/// A citação e a parte contígua do contexto que o Delta entregou com ela.
struct QuoteText {
    before: String,
    quote: String,
    after: String,
}

enum ParsedQuote {
    Complete(QuoteText),
    Truncated,
}

struct DeliveredQuote {
    text: QuoteText,
    message_start: usize,
}

/// As citações entregues de cada cadeia, na ordem das mensagens da pessoa.
fn delivered_quotes(data: &ThreadData, chains: &[Vec<DeltaComment>]) -> Vec<Vec<DeliveredQuote>> {
    let mut by_delivery = BTreeMap::<usize, Vec<(usize, &DeltaComment)>>::new();
    for (index, chain) in chains.iter().enumerate() {
        for comment in chain.iter().filter(|comment| !comment.agent) {
            if let Some(at) = comment.delivered_at {
                by_delivery.entry(at).or_default().push((index, comment));
            }
        }
    }

    let mut quotes: Vec<Vec<DeliveredQuote>> = (0..chains.len()).map(|_| Vec::new()).collect();
    for (message, text) in &data.delivered_comments {
        let mut delivered: Vec<_> = by_delivery
            .range(message.start..message.end.max(message.start + 1))
            .flat_map(|(_, comments)| comments.iter().copied())
            .collect();
        delivered.sort_by(|(_, a), (_, b)| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
        for block in delivered_blocks(text) {
            let Some(chain) = block.chain(&delivered, chains) else {
                continue;
            };
            delivered.retain(|(index, _)| *index != chain);
            if let ParsedQuote::Complete(text) = block.quote {
                quotes[chain].push(DeliveredQuote {
                    text,
                    message_start: message.start,
                });
            }
        }
    }
    quotes
}

struct DeliveredBlock {
    quote: ParsedQuote,
    comments: Vec<String>,
}

fn delivered_blocks(text: &str) -> impl Iterator<Item = DeliveredBlock> + '_ {
    const OPEN: &str = "<comments>";
    const CLOSE: &str = "</comments>";
    let mut open = Vec::new();
    let mut blocks = Vec::new();
    for (at, _) in text.match_indices('<') {
        if text[at..].starts_with(OPEN) {
            open.push((at + OPEN.len(), blocks.len()));
        } else if text[at..].starts_with(CLOSE)
            && let Some((start, first_child)) = open.pop()
        {
            // A closed parent makes its nested blocks invalid. Children of an unclosed
            // parent can still be later independent blocks after a missing closing tag.
            blocks.truncate(first_child);
            blocks.push(start..at);
        }
    }
    blocks
        .into_iter()
        .filter_map(|range| DeliveredBlock::parse(&text[range]))
}

impl DeliveredBlock {
    fn parse(body: &str) -> Option<Self> {
        let context = body.trim_start().strip_prefix("<context>")?;
        let (context, mut items) = context.split_once("</context>")?;
        let quote = parse_context(context)?;
        let mut comments = Vec::new();
        while !items.trim_start().is_empty() {
            let (text, rest) = parse_delivered_comment(items.trim_start())?;
            comments.push(text);
            items = rest;
        }
        (!comments.is_empty()).then_some(Self { quote, comments })
    }

    fn chain(
        &self,
        delivered: &[(usize, &DeltaComment)],
        chains: &[Vec<DeltaComment>],
    ) -> Option<usize> {
        // Re-delivery can include earlier comments and replies. Use the other matching
        // texts in the chain to distinguish it from an unrelated comment with the same text.
        delivered
            .iter()
            .rev()
            .filter(|(_, comment)| self.comments.iter().any(|text| text == comment.text.trim()))
            .max_by_key(|(index, _)| self.matched_entries(&chains[*index]))
            .map(|(index, _)| *index)
    }

    fn matched_entries(&self, mut chain: &[DeltaComment]) -> usize {
        let mut count = 0;
        for text in &self.comments {
            if let Some(index) = chain.iter().position(|comment| text == comment.text.trim()) {
                count += 1;
                chain = &chain[index + 1..];
            }
        }
        count
    }
}

const OMITTED_CONTEXT: &str = "<omitted-context bytes=\"";

fn parse_context(context: &str) -> Option<ParsedQuote> {
    let (before, context) = context.split_once("<quote>")?;
    let (quote, after) = context.split_once("</quote>")?;
    let before = match before.strip_prefix(OMITTED_CONTEXT) {
        Some(marker) => after_omission(marker)?,
        None => before,
    };
    let after = match after.split_once(OMITTED_CONTEXT) {
        Some((after, marker)) if after_omission(marker)?.is_empty() => after,
        Some(_) => return None,
        None => after,
    };
    let before = unescape(before)?;
    let after = unescape(after)?;
    parse_quote(before, quote, after)
}

/// Um trecho omitido continua identificando o bloco, mas não fornece uma citação inteira.
fn parse_quote(before: String, quote: &str, after: String) -> Option<ParsedQuote> {
    const OMITTED: &str = "<omitted bytes=\"";
    let Some((first, rest)) = quote.split_once(OMITTED) else {
        return Some(ParsedQuote::Complete(QuoteText {
            before,
            quote: unescape(quote)?,
            after,
        }));
    };
    unescape(first)?;
    for part in rest.split(OMITTED) {
        unescape(after_omission(part)?)?;
    }
    Some(ParsedQuote::Truncated)
}

fn after_omission(marker: &str) -> Option<&str> {
    let (bytes, close) = marker.split_once('"')?;
    bytes.parse::<usize>().ok()?;
    close.trim_start().strip_prefix("/>")
}

fn parse_delivered_comment(text: &str) -> Option<(String, &str)> {
    let attribute = text
        .strip_prefix("<comment ")?
        .trim_start()
        .strip_prefix("from=")?;
    let (author, body) = if let Some(attribute) = attribute.strip_prefix('"') {
        attribute.split_once('"')?
    } else {
        attribute.strip_prefix('\'')?.split_once('\'')?
    };
    unescape(author)?;
    let (body, rest) = body
        .trim_start()
        .strip_prefix('>')?
        .split_once("</comment>")?;
    Some((unescape(body)?, rest))
}

fn unescape(mut text: &str) -> Option<String> {
    if text.contains('<') {
        return None;
    }
    let mut decoded = String::with_capacity(text.len());
    while let Some((prefix, entity)) = text.split_once('&') {
        let (entity, rest) = entity.split_once(';')?;
        let value = match entity {
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            "amp" => '&',
            _ => numeric_entity(entity)?,
        };
        decoded.push_str(prefix);
        decoded.push(value);
        text = rest;
    }
    decoded.push_str(text);
    Some(decoded)
}

fn numeric_entity(entity: &str) -> Option<char> {
    let value = if let Some(hex) = entity.strip_prefix("#x") {
        u32::from_str_radix(hex, 16).ok()?
    } else {
        entity.strip_prefix('#')?.parse().ok()?
    };
    char::from_u32(value)
}

/// A mensagem da pessoa que contém a âncora da entrega.
fn deliverer(spans: &[Span], at: usize) -> Option<&Span> {
    spans
        .iter()
        .find(|span| span.role == Role::User && span.holds(at, at))
}

/// Onde cada comentário foi entregue no `buffer`, pelo id.
pub(super) fn deliveries(data: &ThreadData) -> BTreeMap<String, usize> {
    data.comment_deliveries
        .iter()
        .filter_map(|entry| {
            let id = entry.get("key")?.as_str()?;
            let at = data
                .anchors
                .resolve(entry.get("value")?, data.buffer.len())?;
            Some((id.to_owned(), at))
        })
        .collect()
}

/// O comentário de uma entrada do `comment_set`; `None` sem id ou sem texto.
fn parse(
    entry: &Value,
    data: &ThreadData,
    buffer: &str,
    names: &Names,
    deliveries: &BTreeMap<String, usize>,
) -> Option<DeltaComment> {
    let value = entry.get("value")?;
    let id = value
        .get("id")
        .or_else(|| entry.get("key"))?
        .as_str()?
        .to_owned();
    let text_range = value.get("text")?;
    let resolved = |anchor: &str, len| data.anchors.resolve(text_range.get(anchor)?, len);
    let text = buffer
        .get(resolved("start", buffer.len())?..resolved("end", buffer.len())?)?
        .to_owned();
    let target = value.get("target")?;
    let target_range = (|| {
        let buffer = &data.buffer;
        let from = data.anchors.resolve(target.get("start")?, buffer.len())?;
        let to = data.anchors.resolve(target.get("end")?, buffer.len())?;
        (!buffer.get(from..to)?.is_empty()).then_some((from, to))
    })();
    let creator = value.get("creator");
    let agent = names.agent_replies.contains(&id)
        || creator.is_some_and(|creator| names.agents.contains(&creator.to_string()));
    let author = creator
        .and_then(|creator| names.people.get(&creator.to_string()))
        .or(names.first_person.as_ref())
        .cloned()
        .unwrap_or_else(|| UNKNOWN_AUTHOR.to_owned());
    Some(DeltaComment {
        delivered_at: deliveries.get(&id).copied(),
        id,
        target: target.to_string(),
        target_range,
        text,
        author,
        agent,
        created_at: value.get("created_at_ms").and_then(Value::as_i64),
    })
}

/// Quem escreve na thread: os nomes das pessoas pelo ator, os atores dos agentes e as respostas
/// do agente.
struct Names {
    people: BTreeMap<String, String>,
    first_person: Option<String>,
    agents: BTreeSet<String>,
    agent_replies: BTreeSet<String>,
}

impl Names {
    fn of(data: &ThreadData) -> Self {
        let mut people = BTreeMap::new();
        let mut first_person = None;
        for segment in &data.messages {
            if let SegmentValue::User(user) = &segment.value
                && let Some(name) = user.author_name.as_ref().filter(|name| !name.is_empty())
            {
                first_person.get_or_insert_with(|| name.clone());
                if let Some(author) = &user.author_uuid {
                    people.insert(author.to_string(), name.clone());
                }
            }
        }
        Self {
            people,
            first_person,
            agents: data
                .agent_actors
                .iter()
                .map(|actor| actor.key.to_string())
                .collect(),
            agent_replies: data
                .agent_comment_replies
                .iter()
                .filter_map(|entry| Some(entry.get("value")?.as_str()?.to_owned()))
                .collect(),
        }
    }
}
