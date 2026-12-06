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
    let quotes = delivered_quotes(data, &comments);
    let mut chains: Vec<Vec<DeltaComment>> = Vec::new();
    let mut by_target: BTreeMap<String, usize> = BTreeMap::new();
    for comment in comments {
        let index = *by_target.entry(comment.target.clone()).or_insert_with(|| {
            chains.push(Vec::new());
            chains.len() - 1
        });
        chains[index].push(comment);
    }
    for mut chain in chains {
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
        match chain_groups(data, spans, &chain, &quotes) {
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
    quotes: &BTreeMap<String, DeliveredQuote>,
) -> Result<Vec<(ImportedAddition, usize)>, Unplaced> {
    let Passage {
        span,
        quote,
        text,
        offset,
    } = passage(data, spans, chain, quotes)?;
    let (before, after) = surrounding(&text, offset..offset + quote.len());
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
    text: String,
    offset: usize,
}

/// O trecho da cadeia: o das âncoras do alvo, quando elas se resolvem, ou o `<quote>` que a
/// mensagem da pessoa entregou com o primeiro comentário dela.
///
/// O alvo do Delta é um fragmento do CRDT. Quando nenhuma âncora resolvida alcança a inserção
/// dele, como nas threads do Claude Agent, o trecho é a última ocorrência do `<context>` no
/// `buffer` antes da mensagem que entregou, num texto importado e fora das respostas do agente: o
/// comentário só pode ser sobre um texto que já existia quando foi entregue.
fn passage<'a>(
    data: &'a ThreadData,
    spans: &'a [Span],
    chain: &[DeltaComment],
    quotes: &BTreeMap<String, DeliveredQuote>,
) -> Result<Passage<'a>, Unplaced> {
    if let Some((from, to)) = chain.first().and_then(|comment| comment.target_range) {
        return landing(data, spans, from, to);
    }
    let delivered = chain
        .iter()
        .find_map(|comment| quotes.get(&comment.id))
        .filter(|delivered| !delivered.quote.is_empty())
        .ok_or(Unplaced::Unresolved)?;
    let context = format!("{}{}{}", delivered.before, delivered.quote, delivered.after);
    let earlier = data
        .buffer
        .get(..delivered.message_start)
        .ok_or(Unplaced::Unresolved)?;
    let mut why = Unplaced::Unresolved;
    for (at, _) in earlier.rmatch_indices(&context) {
        let from = at + delivered.before.len();
        match landing(data, spans, from, from + delivered.quote.len()) {
            Ok(passage) => return Ok(passage),
            Err(Unplaced::InReply) => why = Unplaced::InReply,
            Err(Unplaced::Unresolved) => {}
        }
    }
    Err(why)
}

/// Por que o trecho de uma cadeia não entra.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unplaced {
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
    let span = spans
        .iter()
        .find(|span| span.holds(from, to))
        .ok_or(Unplaced::Unresolved)?;
    // Inside a segment, only the markup of the agent's replies has no place in the text.
    let (text, offset) = span
        .comment_text(from - span.start, quote.len())
        .ok_or(Unplaced::InReply)?;
    Ok(Passage {
        span,
        quote,
        text: text.into_owned(),
        offset,
    })
}

/// A citação que uma mensagem da pessoa entregou com um comentário: o `<quote>`, o texto em
/// volta dele no `<context>`, sem as marcas de corte, e onde a mensagem começa no `buffer`.
#[derive(Debug)]
struct DeliveredQuote {
    before: String,
    quote: String,
    after: String,
    message_start: usize,
}

/// A citação entregue com cada comentário da pessoa, pelo id.
///
/// Cada mensagem traz um bloco `<comments>` por cadeia, na ordem em que os comentários foram
/// feitos. Um bloco é de um comentário entregue pela mensagem cujo texto está num `<comment>`
/// dele; entre comentários de texto igual, vale a ordem.
fn delivered_quotes(
    data: &ThreadData,
    comments: &[DeltaComment],
) -> BTreeMap<String, DeliveredQuote> {
    let mut quotes = BTreeMap::new();
    for (message, text) in &data.delivered_comments {
        let mut delivered: Vec<&DeltaComment> = comments
            .iter()
            .filter(|comment| {
                !comment.agent
                    && comment
                        .delivered_at
                        .is_some_and(|at| at == message.start || message.contains(&at))
            })
            .collect();
        delivered.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
        for block in delivered_blocks(text) {
            let Some(index) = delivered
                .iter()
                .position(|comment| block.comments.contains(&comment.text))
            else {
                continue;
            };
            let comment = delivered.remove(index);
            quotes.insert(
                comment.id.clone(),
                DeliveredQuote {
                    before: block.before,
                    quote: block.quote,
                    after: block.after,
                    message_start: message.start,
                },
            );
        }
    }
    quotes
}

/// Um bloco `<comments>` entregue: o texto em volta da citação, a citação e o texto de cada
/// `<comment>`.
struct DeliveredBlock {
    before: String,
    quote: String,
    after: String,
    comments: Vec<String>,
}

const OMITTED_CONTEXT: &str = "<omitted-context ";

/// Os blocos `<comments>` do texto que o Delta entregou ao agente, como o prompt dele descreve:
/// `<context>` com o `<quote>` dentro, e um `<comment from="…">` por comentário.
fn delivered_blocks(text: &str) -> Vec<DeliveredBlock> {
    let mut blocks = Vec::new();
    let mut rest = text;
    while let Some((_, body)) = rest.split_once("<comments>") {
        let Some((body, next)) = body.split_once("</comments>") else {
            break;
        };
        rest = next;
        let Some((_, context)) = body.split_once("<context>") else {
            continue;
        };
        let Some((context, mut items)) = context.split_once("</context>") else {
            continue;
        };
        let Some((before, quoted)) = context.split_once("<quote>") else {
            continue;
        };
        let Some((quote, after)) = quoted.split_once("</quote>") else {
            continue;
        };
        let mut comments = Vec::new();
        while let Some((_, item)) = items.split_once("<comment ") {
            let Some((_, item)) = item.split_once('>') else {
                break;
            };
            let Some((comment, next)) = item.split_once("</comment>") else {
                break;
            };
            comments.push(unescape(comment));
            items = next;
        }
        // An `<omitted-context …/>` stands for text cut from the context; what is left of the
        // context on each side is next to the quote.
        let before = before
            .rsplit_once(OMITTED_CONTEXT)
            .map_or(before, |(_, kept)| {
                kept.split_once("/>").map_or(kept, |(_, kept)| kept)
            });
        let after = after
            .split_once(OMITTED_CONTEXT)
            .map_or(after, |(kept, _)| kept);
        blocks.push(DeliveredBlock {
            before: unescape(before),
            quote: unescape(quote),
            after: unescape(after),
            comments,
        });
    }
    blocks
}

/// O texto de um elemento entregue, sem o escape do XML.
fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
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
        let len = data.buffer.len();
        let from = data.anchors.resolve(target.get("start")?, len)?;
        let to = data.anchors.resolve(target.get("end")?, len)?;
        (from < to).then_some((from, to))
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
