//! Comments on the transcript (#177), as in the reference.
//!
//! The person selects an excerpt of the conversation and types a comment about it, which goes to
//! the agent with the next message as a `<comments>` group, the selection in `<quote>` and each
//! comment in `<comment from="…">`. The agent answers a comment in a `<comment-reply>` block at the start of a line, which the
//! transcript shows in the comment's chain instead of the agent's prose.
//!
//! The groups a message delivered are a [`ContentBlock::Comments`] of the message, so they live
//! and go away with it, a fork copies them, and the chains are read back from the transcript.

use std::fmt::Write as _;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::{CommentId, ContentBlock, Message, MessageId, Role, Timestamp};

pub use crate::comment_file::{ExcerptLine, FileExcerpt, TextPoint, paragraph_at};

/// Who the agent's replies are from in a chain sent back to it.
pub const AGENT_AUTHOR: &str = "agent";

/// How much text around the quote the agent gets on each side, in bytes, at most.
pub const CONTEXT_BYTES: usize = 240;

const REPLY_OPEN: &str = "<comment-reply>";
const REPLY_CLOSE: &str = "</comment-reply>";
/// Where a long selector of a reply leaves text out.
const ELISION: &str = "[...]";

/// The comment groups a message of the person delivers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comments {
    pub groups: Vec<CommentGroup>,
}

/// A comment about an excerpt of a message, with the chain it started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentGroup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<CommentId>,
    /// The message the excerpt was taken from.
    pub message: MessageId,
    /// Where the excerpt starts in the message's transcript text with folds open, in bytes.
    pub offset: usize,
    /// The text right before the excerpt, which locates it for the agent.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub before: String,
    /// The excerpt the person selected.
    pub quote: String,
    /// The text right after the excerpt.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub after: String,
    /// The original comment first, then the replies in order.
    pub comments: Vec<CommentEntry>,
    /// Where the excerpt is when it is of a file or of the review diff, not of a message (#208);
    /// `message` and `offset` then name no excerpt of the transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<FileExcerpt>,
}

/// One comment of a chain and who wrote it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentEntry {
    pub from: String,
    pub text: String,
    /// When it was written, kept for a comment brought from another app (#193); a comment written
    /// in the Trama goes with the message that delivers it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<Timestamp>,
}

impl CommentEntry {
    pub fn new(from: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            from: from.into(),
            text: text.into(),
            created_at: None,
        }
    }

    /// The comment, written at `at`.
    #[must_use]
    pub const fn at(mut self, at: Timestamp) -> Self {
        self.created_at = Some(at);
        self
    }
}

impl Comments {
    /// The groups as the model reads them: one `<comments>` element each, as in the reference.
    pub fn as_model_text(&self) -> String {
        self.groups
            .iter()
            .map(|group| group.as_model_text(&self.groups))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// What the person's message shows for its comments, as the reference's "1 comment".
    pub fn label(&self) -> String {
        match self.groups.len() {
            1 => "1 comment".to_owned(),
            count => format!("{count} comments"),
        }
    }
}

impl CommentGroup {
    /// Whether these deliveries belong to the same chain. Older groups have no explicit ID.
    pub fn same_chain(&self, other: &Self) -> bool {
        match (self.id, other.id) {
            (Some(left), Some(right)) => left == right,
            (None, None) => {
                self.message == other.message
                    && self.offset == other.offset
                    && self.quote == other.quote
                    && self.comments.first() == other.comments.first()
            }
            _ => false,
        }
    }

    fn model_context(&self) -> String {
        format!(
            "{}<quote>{}</quote>{}",
            context_text(&self.before),
            escape(&self.quote),
            context_text(&self.after),
        )
    }

    fn as_model_text(&self, siblings: &[Self]) -> String {
        let mut text = String::from("<comments>\n");
        match &self.file {
            Some(excerpt) => {
                let _ = writeln!(text, "  <file>{}</file>", escape(&excerpt.path));
                let context = excerpt.model_context();
                if !context.is_empty() {
                    let _ = writeln!(text, "  <context>\n{context}\n  </context>");
                }
            }
            None => {
                let _ = writeln!(text, "  <context>{}</context>", self.model_context());
            }
        }
        for comment in &self.comments {
            let _ = writeln!(
                text,
                "  <comment from=\"{}\">{}</comment>",
                escape_attribute(&comment.from),
                escape(&comment.text),
            );
        }
        if self.file.is_some() {
            let _ = writeln!(
                text,
                "  <reply-with>\n<comment-reply>\n{}\n</comment-reply>\n  </reply-with>",
                self.reply_selectors(siblings).join("\n"),
            );
        }
        text.push_str("</comments>");
        text
    }

    /// The fewest selectors that tell a file comment from the others the agent reads with it, as
    /// the reference's `minimal_unique_chain_selectors`: its file, then its quote, then its first
    /// comment.
    fn reply_selectors(&self, siblings: &[Self]) -> Vec<String> {
        let Some(excerpt) = &self.file else {
            return Vec::new();
        };
        let others: Vec<&Self> = siblings
            .iter()
            .filter(|other| !std::ptr::eq(*other, self))
            .filter(|other| {
                other
                    .file
                    .as_ref()
                    .is_some_and(|file| file.path == excerpt.path)
            })
            .collect();
        let mut selectors = vec![format!("<file>{}</file>", escape(&excerpt.path))];
        if others.is_empty() {
            return selectors;
        }
        selectors.push(format!("<quote>{}</quote>", escape(&self.quote)));
        if others.iter().any(|other| other.quote == self.quote)
            && let Some(first) = self.comments.first()
        {
            selectors.push(format!(
                "<comment from=\"{}\">{}</comment>",
                escape_attribute(&first.from),
                escape(&first.text),
            ));
        }
        selectors
    }
}

/// The context keeps its `<omitted-context …/>` markers as markup and escapes the rest.
fn context_text(context: &str) -> String {
    let mut text = String::new();
    let mut rest = context;
    while let Some(start) = rest.find("<omitted-context bytes=\"") {
        let Some(end) = rest[start..].find("\"/>").map(|end| start + end + 3) else {
            break;
        };
        let bytes = &rest[start + "<omitted-context bytes=\"".len()..end - 3];
        if bytes.is_empty() || !bytes.bytes().all(|byte| byte.is_ascii_digit()) {
            break;
        }
        text.push_str(&escape(&rest[..start]));
        text.push_str(&rest[start..end]);
        rest = &rest[end..];
    }
    text.push_str(&escape(rest));
    text
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn escape_attribute(text: &str) -> String {
    escape(text).replace('"', "&quot;")
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}

/// The text around the quote at `quote` in the message's text that the agent gets with it.
///
/// It is the rest of the quote's paragraph on each side, cut at [`CONTEXT_BYTES`] with an
/// `<omitted-context>` marker that says how much was left out.
pub fn surrounding(text: &str, quote: Range<usize>) -> (String, String) {
    let paragraph_start = text[..quote.start].rfind("\n\n").map_or(0, |at| at + 2);
    let paragraph_end = text[quote.end..]
        .find("\n\n")
        .map_or(text.len(), |at| quote.end + at);
    let mut start = paragraph_start.max(quote.start.saturating_sub(CONTEXT_BYTES));
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let mut end = paragraph_end.min(quote.end + CONTEXT_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut before = String::new();
    if start > paragraph_start {
        let _ = write!(
            before,
            "<omitted-context bytes=\"{}\"/>",
            start - paragraph_start
        );
    }
    before.push_str(&text[start..quote.start]);
    let mut after = text[quote.end..end].to_owned();
    if end < paragraph_end {
        let _ = write!(
            after,
            "<omitted-context bytes=\"{}\"/>",
            paragraph_end - end
        );
    }
    (before, after)
}

/// An answer the agent gave to a comment, with the selectors it named the comment by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedReply {
    /// The file a reply to a file or diff comment names (#208).
    pub file: Option<String>,
    pub quote: Option<String>,
    pub context: Option<String>,
    pub comment: Option<CommentEntry>,
    pub text: String,
}

/// A closed `<comment-reply>` block: where it is in the text, its line break included, and where
/// its inner text is.
type ReplyBlock = (Range<usize>, Range<usize>);

/// Where each closed `<comment-reply>` block of the text is, and where an unclosed one starts, as
/// one still streaming.
fn reply_blocks(text: &str) -> (Vec<ReplyBlock>, Option<usize>) {
    let mut blocks = Vec::new();
    let mut at = 0;
    while let Some(found) = text[at..].find(REPLY_OPEN) {
        let start = at + found;
        if start > 0 && !text[..start].ends_with('\n') {
            at = start + REPLY_OPEN.len();
            continue;
        }
        let inner = start + REPLY_OPEN.len();
        let Some(close) = text[inner..].find(REPLY_CLOSE) else {
            return (blocks, Some(start));
        };
        let inner_end = inner + close;
        let mut end = inner_end + REPLY_CLOSE.len();
        if text[end..].starts_with('\n') {
            end += 1;
        }
        blocks.push((start..end, inner..inner_end));
        at = end;
    }
    (blocks, None)
}

/// The `<comment-reply>` blocks the agent's text holds, each at the start of a line.
pub fn comment_replies(text: &str) -> Vec<ParsedReply> {
    reply_blocks(text)
        .0
        .into_iter()
        .map(|(_, inner)| parse_reply(&text[inner]))
        .collect()
}

/// The transcript byte ranges occupied by reply markup, including a reply still streaming.
pub fn reply_omissions(text: &str) -> impl Iterator<Item = Range<usize>> {
    let (blocks, open) = reply_blocks(text);
    blocks
        .into_iter()
        .map(|(block, _)| block)
        .chain(open.map(|start| start..text.len()))
}

/// The `<comment-reply>` blocks of the agent's text while it streams: the closed ones and the one
/// still open, as far as its answer came, once its selectors are complete.
fn streaming_replies(text: &str) -> Vec<ParsedReply> {
    let (blocks, open) = reply_blocks(text);
    let mut replies: Vec<ParsedReply> = blocks
        .into_iter()
        .map(|(_, inner)| parse_reply(&text[inner]))
        .collect();
    if let Some(start) = open {
        let inner = &text[start + REPLY_OPEN.len()..];
        // The closing tag may have arrived in part.
        let inner = (1..REPLY_CLOSE.len())
            .rev()
            .find_map(|length| inner.strip_suffix(&REPLY_CLOSE[..length]))
            .unwrap_or(inner);
        let reply = parse_reply(inner);
        if (reply.file.is_some()
            || reply.quote.is_some()
            || reply.context.is_some()
            || reply.comment.is_some())
            && !reply.text.is_empty()
            && !reply.text.starts_with('<')
        {
            replies.push(reply);
        }
    }
    replies
}

/// The chains with the replies of the agent's texts still streaming in the message `message`.
///
/// The reply still open joins as far as it came, so the transcript shows the answer as it
/// arrives, as the reference. The recorded chains must exclude replies from the streaming turn.
pub fn with_live_replies(
    threads: &[CommentThread],
    message: MessageId,
    texts: &[&str],
    delivery: Option<MessageId>,
) -> Vec<CommentThread> {
    let mut threads = threads.to_vec();
    for text in texts {
        attach_replies(&mut threads, message, streaming_replies(text), delivery);
    }
    threads
}

/// The agent's text as the transcript shows it: without its `<comment-reply>` blocks, which show
/// in their comments' chains, nor one still streaming.
pub fn without_replies(text: &str) -> String {
    let (blocks, open) = reply_blocks(text);
    if blocks.is_empty() && open.is_none() {
        return text.to_owned();
    }
    let mut shown = String::new();
    let mut at = 0;
    for (block, _) in blocks {
        shown.push_str(&text[at..block.start]);
        at = block.end;
    }
    shown.push_str(&text[at..open.unwrap_or(text.len())]);
    shown.trim_end().to_owned()
}

fn parse_reply(inner: &str) -> ParsedReply {
    let mut reply = ParsedReply {
        file: None,
        quote: None,
        context: None,
        comment: None,
        text: String::new(),
    };
    let mut rest = inner.trim_start();
    loop {
        if let Some((quote, after)) = element(rest, "<quote>", "</quote>") {
            reply.quote = Some(unescape(quote));
            rest = after;
        } else if let Some((context, after)) = element(rest, "<context>", "</context>") {
            if let Some((quote, _)) = context
                .find("<quote>")
                .and_then(|at| element(&context[at..], "<quote>", "</quote>"))
            {
                reply.quote.get_or_insert_with(|| unescape(quote));
            }
            reply.context = Some(unescape(context));
            rest = after;
        } else if let Some((file, after)) = element(rest, "<file>", "</file>") {
            reply.file = Some(unescape(file));
            rest = after;
        } else if rest.starts_with("<comment ") {
            let Some((comment, after)) = rest.split_once("</comment>") else {
                break;
            };
            if let Some((from, text)) = comment
                .strip_prefix("<comment from=\"")
                .and_then(|body| body.split_once("\">"))
            {
                reply.comment = Some(CommentEntry::new(unescape(from), unescape(text)));
            }
            rest = after;
        } else {
            break;
        }
        rest = rest.trim_start();
    }
    rest.trim().clone_into(&mut reply.text);
    reply
}

/// The inner text of the element `rest` starts with, and what follows it.
fn element<'a>(rest: &'a str, open: &str, close: &str) -> Option<(&'a str, &'a str)> {
    let body = rest.strip_prefix(open)?;
    let end = body.find(close)?;
    Some((&body[..end], &body[end + close.len()..]))
}

/// Whether the selector names the text: the same text, or its parts in order where the agent
/// left text out with `[...]`.
fn names(selector: &str, text: &str) -> bool {
    let selector = selector.trim();
    if !selector.contains(ELISION) {
        return selector == text.trim();
    }
    let mut parts = selector.split(ELISION);
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.trim().strip_prefix(first.trim_start()) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let last = parts.pop().unwrap_or_default();
    for part in parts {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last.trim_end())
}

/// A comment's chain as the transcript shows it: the group as it was last delivered and the
/// agent's replies since.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentThread {
    pub group: CommentGroup,
    /// The message of the person that delivered the group last.
    pub delivered_in: MessageId,
    pub replies: Vec<CommentReply>,
}

/// An answer of the agent in a comment's chain, and the message that holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentReply {
    pub message: MessageId,
    pub text: String,
}

impl CommentThread {
    /// The whole chain, the agent's replies since the last delivery included.
    pub fn chain(&self) -> Vec<CommentEntry> {
        let mut chain = self.group.comments.clone();
        chain.extend(
            self.replies
                .iter()
                .map(|reply| CommentEntry::new(AGENT_AUTHOR, reply.text.clone())),
        );
        chain
    }

    fn named_by(&self, reply: &ParsedReply) -> bool {
        let file = reply.file.as_deref().is_none_or(|file| {
            self.group
                .file
                .as_ref()
                .is_some_and(|excerpt| file == excerpt.path)
        });
        let quote = reply
            .quote
            .as_deref()
            .is_none_or(|quote| names(quote, &self.group.quote));
        let context = reply
            .context
            .as_deref()
            .is_none_or(|context| names(context, &unescape(&self.group.model_context())));
        file && quote
            && context
            && reply
                .comment
                .as_ref()
                .is_none_or(|selector| self.has_comment(selector))
    }

    fn has_comment(&self, selector: &CommentEntry) -> bool {
        self.group
            .comments
            .iter()
            .any(|comment| comment.from == selector.from && names(&selector.text, &comment.text))
            || (selector.from == AGENT_AUTHOR
                && self
                    .replies
                    .iter()
                    .any(|reply| names(&selector.text, &reply.text)))
    }
}

/// The comment chains of the transcript's messages, in the order they were first delivered.
///
/// A group delivered again continues its chain; a reply joins the chain it identifies.
pub fn comment_threads<'a>(messages: impl IntoIterator<Item = &'a Message>) -> Vec<CommentThread> {
    let mut threads: Vec<CommentThread> = Vec::new();
    let mut delivery = None;
    for message in messages {
        if message.role == Role::User {
            delivery = Some(message.id);
        }
        for block in &message.content {
            match (message.role, block) {
                (Role::User, ContentBlock::Comments(comments)) => {
                    for group in &comments.groups {
                        deliver(&mut threads, group, message.id);
                    }
                }
                (Role::Assistant, ContentBlock::Text { text }) if !threads.is_empty() => {
                    attach_replies(&mut threads, message.id, comment_replies(text), delivery);
                }
                _ => {}
            }
        }
    }
    threads
}

fn attach_replies(
    threads: &mut [CommentThread],
    message: MessageId,
    replies: Vec<ParsedReply>,
    delivery: Option<MessageId>,
) {
    for reply in replies {
        let unique_match = |delivery: Option<MessageId>| {
            let mut matching = threads.iter().enumerate().filter(|(_, thread)| {
                delivery.is_none_or(|id| thread.delivered_in == id) && thread.named_by(&reply)
            });
            let (index, _) = matching.next()?;
            matching.next().is_none().then_some(index)
        };
        // The scaffold only needs to distinguish the file comments in its own delivery.
        let in_delivery = reply
            .file
            .as_ref()
            .and(delivery)
            .and_then(|id| unique_match(Some(id)));
        if let Some(index) = in_delivery.or_else(|| unique_match(None)) {
            threads[index].replies.push(CommentReply {
                message,
                text: reply.text,
            });
        }
    }
}

fn deliver(threads: &mut Vec<CommentThread>, group: &CommentGroup, message: MessageId) {
    if group.comments.is_empty() {
        return;
    }
    let mut thread = CommentThread {
        group: group.clone(),
        delivered_in: message,
        replies: Vec::new(),
    };
    match threads
        .iter_mut()
        .find(|known| known.group.same_chain(group))
    {
        Some(known) => {
            let mut chain = known.chain();
            let seen = chain
                .iter()
                .zip(&group.comments)
                .take_while(|(old, new)| old == new)
                .count();
            chain.extend_from_slice(&group.comments[seen..]);
            thread.group.comments = chain;
            *known = thread;
        }
        None => threads.push(thread),
    }
}

#[cfg(test)]
#[path = "comment_tests.rs"]
mod tests;
