//! O que o `trama` mostra (H06): o texto da resposta no stdout conforme chega e o resto no stderr
//! em linhas curtas, ou, com `--json`, só o resultado no fim.

use std::fmt::Display;
use std::fmt::Write as _;
use std::io::Write;
use std::time::Duration;

use jiff::tz::TimeZone;
use serde_json::{Value, json};
use trama_core::external::ExternalEvent;
use trama_core::{
    CompactionMethod, ContentBlock, HookEvent, HookNotice, HookNoticeKind, Message, QueuedMessage,
    Role, SettingsChange, SettingsChangeScope, StopReason, ThreadId, Timestamp, TokenUsage, Turn,
    TurnState,
};
use trama_runtime::ipc::WorkspaceNotes;
use trama_runtime::{CheckoutThread, SyncWarning, TurnEvent};

use crate::children::{self, Children};
use crate::external::{External, Shown};

/// O código de saída de um turno `completed`.
pub const COMPLETED: u8 = 0;
/// O código de saída de um turno `failed` ou de um erro antes do turno.
pub const FAILED: u8 = 1;
/// O código de saída de um turno `cancelled`, o de um processo interrompido por SIGINT.
pub const CANCELLED: u8 = 130;
/// O código de saída de um erro de uso.
pub const USAGE: u8 = 2;
/// O código de saída de um prompt que um hook `UserPromptSubmit` recusou (I24): nada foi gravado.
pub const BLOCKED: u8 = 3;

/// As flags do `trama run` que não valem para o prompt que entra na fila (H08, H52): quem lê a
/// mensagem é o turno do processo que o executa, no modelo e com as settings dele.
#[derive(Debug, Clone, Copy, Default)]
pub struct QueuedFlags {
    /// O `--model`.
    pub model: bool,
    /// O `--sandbox`.
    pub sandbox: bool,
}

/// A espera a partir da qual uma nova tentativa é avisada mesmo sem texto mostrado (F03).
const VISIBLE_WAIT: Duration = Duration::from_secs(3);

/// O código de saída do processo para o estado final do turno (H22).
pub const fn status(state: &TurnState) -> u8 {
    match state {
        TurnState::Completed { .. } => COMPLETED,
        TurnState::Cancelled => CANCELLED,
        _ => FAILED,
    }
}

/// Onde o `trama` escreve, e o que já escreveu na resposta em curso.
#[derive(Debug)]
pub struct Output<O, E> {
    out: O,
    err: E,
    json: bool,
    /// Se o stdout recebeu texto sem a quebra de linha do fim.
    open_line: bool,
    /// O bloco de raciocínio que já foi avisado.
    thinking: Option<usize>,
    /// Se a tentativa em curso já mostrou texto, que a próxima vai repetir.
    shown: bool,
    /// O fuso em que os horários aparecem: o do sistema.
    zone: TimeZone,
    /// O que já apareceu do conteúdo externo de um turno do agente.
    external: External,
    /// O que já apareceu das threads filhas dos subagentes (H11).
    children: Children,
    /// A thread filha cujo texto deixou uma linha aberta no stderr.
    child_line: Option<ThreadId>,
    /// Who runs the turn, and so what happens to a request the CLI leaves unanswered.
    runner: Runner,
}

/// Who runs the turn the CLI shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Runner {
    /// This process: a request left unanswered goes back to whoever asked.
    Here,
    /// The open app (#139): a request left unanswered here waits there.
    App,
}

// Uma escrita que falha, como num pipe fechado, não muda o desfecho do turno.
impl<O: Write, E: Write> Output<O, E> {
    pub fn new(out: O, err: E, json: bool) -> Self {
        Self {
            out,
            err,
            json,
            open_line: false,
            thinking: None,
            shown: false,
            zone: TimeZone::system(),
            external: External::new(),
            children: Children::new(),
            child_line: None,
            runner: Runner::Here,
        }
    }

    /// The open app runs the turn (#139): a request the CLI does not answer stays open there.
    pub const fn through_app(&mut self) {
        self.runner = Runner::App;
    }

    /// Shows a request this process left to the app (#180): it waits there when the app heard
    /// it, and goes back to whoever asked when no app is open.
    pub fn left_to_app(&mut self, event: &TurnEvent, heard: bool) {
        let runner = self.runner;
        if heard {
            self.runner = Runner::App;
        }
        self.event(event);
        self.runner = runner;
    }

    /// Avisa quando o diretório virou um workspace novo ou o marcador não pôde ser gravado.
    pub fn workspace(&mut self, notes: &WorkspaceNotes) {
        if let Some(root) = &notes.created {
            let root = root.display();
            self.note(format_args!("{root} virou um workspace novo do Trama"));
        }
        for (dir, reason) in &notes.markers_not_written {
            self.note(format_args!(
                "o marcador do checkout não foi gravado em {}: {reason}",
                dir.display()
            ));
        }
        for warning in &notes.members {
            self.note(format_args!("aviso: {warning}"));
        }
    }

    /// Mostra um evento do turno.
    pub fn event(&mut self, event: &TurnEvent) {
        match event {
            TurnEvent::Text { text, .. } => self.text(text),
            TurnEvent::Thinking { index, .. } => self.thinking(*index),
            TurnEvent::ToolStarted { name, summary, .. } => self.tool(name, summary),
            TurnEvent::Retrying {
                attempt,
                wait,
                message,
                ..
            } => self.retrying(*attempt, *wait, message),
            TurnEvent::External(event) => self.external(event),
            // Sem um terminal para responder, o pedido vai ao agente como `cancelled` quando o
            // evento sai de cena.
            TurnEvent::Permission(prompt) => self.unanswered(
                format_args!("o agente pediu permissão: {}", prompt.request().title),
                "o pedido foi cancelado",
            ),
            TurnEvent::Elicitation(prompt) => self.unanswered(
                format_args!("o agente perguntou: {}", prompt.request().message),
                "o pedido foi cancelado",
            ),
            // Sem resposta, a tool não roda (K11).
            TurnEvent::Confirmation(prompt) => self.unanswered(
                format_args!("o Trama pediu confirmação: {}", prompt.question()),
                "a tool não rodou",
            ),
            // Sem resposta, a pergunta vai ao servidor como `decline` (I37).
            TurnEvent::McpElicitation(prompt) => self.unanswered(
                format_args!(
                    "o servidor MCP `{}` perguntou: {}",
                    prompt.server(),
                    prompt.message()
                ),
                "a pergunta foi recusada",
            ),
            _ => self.notice(event),
        }
    }

    fn notice(&mut self, event: &TurnEvent) {
        match event {
            TurnEvent::Waiting { resume_at } => {
                self.close_line();
                let at = self.local_time(*resume_at);
                self.note(format_args!(
                    "limite de uso: o turno continua em {at} (Ctrl-C cancela)"
                ));
            }
            TurnEvent::Resumed => self.note("o limite de uso voltou: o turno continua"),
            TurnEvent::QueueRead { messages } => {
                self.close_line();
                self.show_queue(messages);
            }
            TurnEvent::NextTurn { ended, next } => self.next_turn(ended, &next.messages),
            TurnEvent::Synced { warnings } => self.synced(warnings),
            TurnEvent::SyncFailed { message } => self.note(format_args!(
                "o checkout não foi sincronizado com a árvore: {message}"
            )),
            TurnEvent::Hook(notice) => {
                self.close_line();
                self.note(hook_notice(notice));
            }
            _ => self.warning(event),
        }
    }

    /// Os avisos do que ficou de fora do turno: settings, hooks, servidores MCP e segredos.
    fn warning(&mut self, event: &TurnEvent) {
        match event {
            TurnEvent::SettingsRejected { problems } => {
                self.close_line();
                for problem in problems {
                    self.note(format_args!(
                        "aviso: {problem}; o Trama segue com as settings que valiam antes"
                    ));
                }
            }
            TurnEvent::SettingsChanged(change) => {
                self.close_line();
                for line in settings_change(change) {
                    self.note(line);
                }
            }
            TurnEvent::HooksLeftOut { problems } => {
                self.close_line();
                for problem in problems {
                    self.note(format_args!("aviso: {problem}; os outros hooks valem"));
                }
            }
            TurnEvent::McpServersLeftOut { problems } => {
                self.close_line();
                for problem in problems {
                    self.note(format_args!("aviso: {problem}"));
                }
            }
            TurnEvent::CacheBreak(event) => {
                self.close_line();
                self.note(format_args!(
                    "aviso: {}",
                    crate::cache_event::describe(event)
                ));
            }
            TurnEvent::MachineLoad(load) => {
                self.close_line();
                self.note(crate::machine_load::describe(load));
            }
            TurnEvent::CheckoutThreads { threads } => {
                self.close_line();
                self.note(checkout_threads(threads));
            }
            TurnEvent::SecretWithheld { warning }
            | TurnEvent::EnvironmentNotice { notice: warning }
            | TurnEvent::IsolationNotice { notice: warning } => {
                self.close_line();
                self.note(format_args!("aviso: {warning}"));
            }
            _ => self.thread_event(event),
        }
    }

    /// Os avisos do freio de repetição (H15), numa linha própria.
    fn repeated(&mut self, event: &TurnEvent) {
        let line = match event {
            TurnEvent::RepeatedToolCall { name } => format!(
                "aviso: `{name}` rodou com a mesma entrada em 3 rodadas seguidas, sem mudança no \
                 disco"
            ),
            TurnEvent::ToolLoopStopped { name } => format!(
                "o turno parou: depois do aviso sobre `{name}`, 2 rodadas passaram sem edição"
            ),
            _ => return,
        };
        self.close_line();
        self.note(line);
    }

    /// Mostra o fim do turno: o resultado em JSON, ou a quebra de linha que faltou e, num turno
    /// que não terminou bem, o motivo no stderr.
    pub fn outcome(&mut self, turn: &Turn) {
        if self.json {
            let _ = writeln!(self.out, "{}", result(turn));
        } else if self.open_line {
            let _ = writeln!(self.out);
        }
        match &turn.state {
            TurnState::Completed {
                stop: StopReason::MaxTokens,
            } => self.note("a resposta parou no limite de saída do modelo"),
            TurnState::Completed {
                stop: StopReason::Refusal,
            } => self.note("o modelo recusou responder"),
            TurnState::Failed {
                category,
                message,
                resume_at,
            } => {
                self.error(format_args!("{}: {message}", category.as_str()));
                if let Some(resume_at) = resume_at {
                    let at = self.local_time(*resume_at);
                    self.note(format_args!("o limite de uso volta em {at}"));
                }
            }
            TurnState::Cancelled => self.note("turno cancelado"),
            _ => {}
        }
    }

    /// Avisa que o prompt entrou na fila do turno aberto da thread (H08): em JSON, a thread e a
    /// mensagem na fila. Avisa também cada uma das `flags` pedidas, que não valem para ela.
    pub fn queued(&mut self, queued: &QueuedMessage, flags: QueuedFlags) {
        let thread = queued.thread_id;
        if self.json {
            let result = json!({ "thread": thread.to_string(), "queued": queued.id.to_string() });
            let _ = writeln!(self.out, "{result}");
        }
        for block in &queued.content {
            if let ContentBlock::Hook(notice) = block {
                self.note(hook_notice(notice));
            }
        }
        self.note(format_args!(
            "a thread {thread} tem um turno aberto: a mensagem ficou na fila, e quem executa o \
             turno a lê na próxima pausa"
        ));
        if flags.model {
            self.note(
                "o --model não vale para a mensagem na fila: o turno que a lê usa o modelo dele",
            );
        }
        if flags.sandbox {
            self.note(
                "o --sandbox não vale para a mensagem na fila: o turno que a lê roda com as \
                 settings do processo que o executa",
            );
        }
    }

    /// Confirma o primeiro Ctrl-C enquanto o cancelamento ainda está em andamento.
    pub fn cancelling(&mut self) {
        self.close_line();
        self.note("cancelando o turno (outro Ctrl-C sai agora)");
    }

    /// Avisa que o processo sai no segundo Ctrl-C, sem esperar o turno cancelado terminar.
    pub fn abandoned(&mut self) {
        self.close_line();
        self.note("saindo sem esperar o turno terminar");
    }

    /// Mostra um erro no stderr.
    pub fn error(&mut self, error: impl Display) {
        self.close_child_line();
        let _ = writeln!(self.err, "erro: {error}");
    }

    /// Mostra os eventos sobre as threads: a compactação da thread, com a reserva quando o Jev não
    /// compacta, e o trabalho das threads filhas dos subagentes.
    fn thread_event(&mut self, event: &TurnEvent) {
        match event {
            TurnEvent::Compacted { method } => {
                self.close_line();
                self.note(format_args!(
                    "a thread foi compactada ({})",
                    compaction_label(*method)
                ));
            }
            TurnEvent::CompactionFailed { message } => {
                self.close_line();
                self.note(format_args!("a compactação da thread falhou: {message}"));
            }
            TurnEvent::JevFallback { message } => {
                self.close_line();
                self.note(format_args!(
                    "o Jev não compactou a thread ({message}); vale o método da referência"
                ));
            }
            TurnEvent::ChildStarted {
                thread,
                parent,
                title,
            } => self.child_started(*thread, *parent, title.as_deref()),
            TurnEvent::Child { thread, event } => self.child(*thread, event),
            other => self.repeated(other),
        }
    }

    /// Um subagente começou a trabalhar: a linha dele fica no nível de quem o abriu.
    fn child_started(&mut self, thread: ThreadId, parent: ThreadId, title: Option<&str>) {
        let depth = self.children.started(thread, parent);
        self.close_line();
        let mother = children::indent(depth - 1);
        match title {
            Some(title) => self.line(format_args!("{mother}· subagente: {title}")),
            None => self.line(format_args!("{mother}· subagente")),
        }
    }

    /// O que um subagente faz, recuado no nível da filha dele: o texto, que com `--json` não
    /// aparece, e as linhas curtas.
    fn child(&mut self, thread: ThreadId, event: &ExternalEvent) {
        let Some((depth, shown)) = self.children.show(thread, event) else {
            return;
        };
        self.close_line();
        let indent = children::indent(depth);
        match shown {
            Shown::Note(line) => self.line(format_args!("{indent}· {line}")),
            Shown::Text { .. } if self.json => {}
            Shown::Text { text, separate } => {
                if separate || self.child_line.is_some_and(|open| open != thread) {
                    self.close_child_line();
                }
                let mut shown = String::new();
                for (index, line) in text.split_inclusive('\n').enumerate() {
                    if index > 0 || self.child_line.is_none() {
                        shown.push_str(&indent);
                    }
                    shown.push_str(line);
                }
                let _ = self.err.write_all(shown.as_bytes());
                let _ = self.err.flush();
                self.child_line = (!text.ends_with('\n')).then_some(thread);
            }
        }
    }

    /// Termina a linha que o texto de um subagente deixou aberta no stderr.
    fn close_child_line(&mut self) {
        if self.child_line.take().is_some() {
            let _ = writeln!(self.err);
        }
    }

    fn thinking(&mut self, index: usize) {
        if self.thinking.replace(index) != Some(index) {
            self.note("pensando…");
        }
    }

    fn next_turn(&mut self, ended: &Turn, messages: &[Message]) {
        self.outcome(ended);
        self.open_line = false;
        self.thinking = None;
        self.shown = false;
        self.external = External::new();
        self.note("a fila abriu o próximo turno (Ctrl-C cancela)");
        self.show_queue(messages);
    }

    fn synced(&mut self, warnings: &[SyncWarning]) {
        for warning in warnings {
            self.note(sync_warning(warning));
        }
    }

    /// Mostra o conteúdo externo: o texto do agente no stdout, com cada mensagem nova num
    /// parágrafo próprio, e o resto em linhas curtas.
    fn external(&mut self, event: &ExternalEvent) {
        match self.external.show(event) {
            Some(Shown::Text { text, separate }) => {
                if separate && !self.json {
                    self.close_line();
                    let _ = writeln!(self.out);
                }
                self.text(&text);
            }
            Some(Shown::Note(line)) => {
                self.close_line();
                self.note(line);
            }
            None => {}
        }
    }

    /// Uma linha curta por mensagem da fila que o turno leu, com a primeira linha do texto dela.
    fn show_queue(&mut self, messages: &[Message]) {
        for message in messages.iter().filter(|message| message.role == Role::User) {
            let text = message
                .content
                .iter()
                .find_map(|block| match block {
                    ContentBlock::Text { text } => {
                        text.lines().find(|line| !line.trim().is_empty())
                    }
                    _ => None,
                })
                .unwrap_or_default();
            self.note(format_args!("da fila: {}", clipped(text)));
        }
    }

    /// Um pedido que o `trama run` não responde, e o que aconteceu com ele.
    fn unanswered(&mut self, request: impl Display, outcome: &str) {
        self.close_line();
        let reason = if self.json {
            "com --json"
        } else {
            "sem terminal para responder"
        };
        let outcome = if self.runner == Runner::App {
            "it waits for an answer in the Trama app"
        } else {
            outcome
        };
        self.note(format_args!("{request}; {reason}, {outcome}"));
    }

    /// Termina as linhas abertas no stdout e no stderr, antes de uma pergunta à pessoa.
    pub fn break_lines(&mut self) {
        self.close_line();
        self.close_child_line();
    }

    /// Uma linha curta por tool, com a resposta retomada numa linha nova depois.
    fn tool(&mut self, name: &str, summary: &str) {
        self.close_line();
        if summary.is_empty() {
            self.note(name);
        } else {
            self.note(format_args!("{name} {summary}"));
        }
    }

    /// Avisa a nova tentativa quando ela vai repetir o texto mostrado ou espera 3 s ou mais, e
    /// começa a resposta nova numa linha própria.
    fn retrying(&mut self, attempt: u32, wait: Duration, message: &str) {
        self.close_line();
        if self.shown || wait >= VISIBLE_WAIT {
            let seconds = format!("{:.1}", wait.as_secs_f64()).replace('.', ",");
            self.note(format_args!(
                "nova tentativa ({attempt}) em {seconds} s: {message}"
            ));
        }
        self.shown = false;
        self.thinking = None;
    }

    /// O instante no fuso de quem roda o `trama`, como `2026-11-18 15:04:05 -03:00`.
    fn local_time(&self, at: Timestamp) -> String {
        jiff::Timestamp::from_millisecond(at.as_millis()).map_or_else(
            |_| at.as_millis().to_string(),
            |at| {
                at.to_zoned(self.zone.clone())
                    .strftime("%Y-%m-%d %H:%M:%S %:z")
                    .to_string()
            },
        )
    }

    /// Termina a linha da resposta que ficou aberta no stdout.
    fn close_line(&mut self) {
        if self.open_line {
            let _ = writeln!(self.out);
            self.open_line = false;
        }
    }

    fn text(&mut self, text: &str) {
        self.shown = true;
        if self.json || text.is_empty() {
            return;
        }
        self.close_child_line();
        let _ = self.out.write_all(text.as_bytes());
        let _ = self.out.flush();
        self.open_line = !text.ends_with('\n');
    }

    /// Uma linha curta no stderr.
    fn note(&mut self, line: impl Display) {
        self.line(format_args!("· {line}"));
    }

    /// Uma linha no stderr, numa linha própria.
    fn line(&mut self, line: impl Display) {
        self.close_child_line();
        let _ = writeln!(self.err, "{line}");
    }
}

/// Quantos caracteres de uma mensagem da fila aparecem no stderr.
const CLIPPED: usize = 80;

/// O texto até [`CLIPPED`] caracteres, com reticências quando ele é maior.
fn clipped(text: &str) -> String {
    let mut chars = text.trim().chars();
    let head: String = chars.by_ref().take(CLIPPED).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// O aviso de um hook que mudou o turno (I19), numa linha: o evento, a tool que ele viu, o hook e
/// o que ele fez.
pub fn hook_notice(notice: &HookNotice) -> String {
    let subject = notice
        .subject
        .as_deref()
        .map(|subject| format!(" em {subject}"))
        .unwrap_or_default();
    let done = match notice.kind {
        HookNoticeKind::Blocked => "bloqueou",
        HookNoticeKind::Context => "acrescentou contexto",
        HookNoticeKind::Message => "avisou",
        HookNoticeKind::Rewrote if notice.event == HookEvent::PreToolUse => "reescreveu o input",
        HookNoticeKind::Rewrote => "trocou o resultado",
        HookNoticeKind::Failed => "falhou, e o turno seguiu",
        HookNoticeKind::Stopped => "pediu para o agente parar",
        HookNoticeKind::Ignored => "foi ignorado",
        HookNoticeKind::Skipped => "não rodou",
        HookNoticeKind::Running => "está rodando",
    };
    let text = notice.text.trim();
    let text = if text.is_empty() {
        String::new()
    } else {
        format!(": {text}")
    };
    format!(
        "hook {}{subject} `{}` {done}{text}",
        notice.event, notice.hook
    )
}

/// O aviso de uma mudança nos hooks ou nos servidores MCP (I46), uma linha por chave, com o valor
/// novo, que mostra o comando que vai rodar.
pub fn settings_change(change: &SettingsChange) -> Vec<String> {
    let scope = match change.scope {
        SettingsChangeScope::Instance => "da instância",
        SettingsChangeScope::Workspace => "do workspace",
        SettingsChangeScope::ClaudeUser => "do usuário no Claude Code",
        SettingsChangeScope::ClaudeProject => "do projeto no Claude Code",
        SettingsChangeScope::ClaudeLocal => "local do Claude Code",
    };
    let barred = if change.barred {
        ", e um hook ConfigChange barrou a mudança"
    } else {
        ""
    };
    let file = change.file.display();
    change
        .keys
        .iter()
        .map(|changed| match &changed.value {
            Some(value) => format!(
                "settings: {} mudou no arquivo {scope} {file}{barred}: {value}",
                changed.key
            ),
            None => format!(
                "settings: {} saiu do arquivo {scope} {file}{barred}",
                changed.key
            ),
        })
        .collect()
}

/// Como a thread foi compactada, em poucas palavras.
pub const fn compaction_label(method: CompactionMethod) -> &'static str {
    match method {
        CompactionMethod::Summary => "resumo",
        CompactionMethod::Anthropic => "nativa da Anthropic",
        CompactionMethod::Responses => "nativa da OpenAI",
        CompactionMethod::Jev => "Jev",
        CompactionMethod::Soft => "suave",
    }
}

/// Quantas outras threads do checkout o aviso mostra antes do "e mais N" (K07).
const SHOWN_CHECKOUT_THREADS: usize = 4;

/// O aviso das outras threads com turno aberto no checkout (#127): o título e o id curto de cada
/// uma, e onde ela trabalha quando é num ambiente remoto.
fn checkout_threads(threads: &[CheckoutThread]) -> String {
    if threads.is_empty() {
        return "aviso: nenhuma outra thread tem turno aberto neste checkout agora".to_owned();
    }
    let shown: Vec<String> = threads
        .iter()
        .take(SHOWN_CHECKOUT_THREADS)
        .map(|thread| {
            let title = thread
                .title
                .as_deref()
                .map_or_else(|| "sem título".to_owned(), |title| format!("\"{title}\""));
            let id = thread.thread.short();
            let remotes: Vec<String> = thread
                .remotes
                .iter()
                .map(|name| format!("@{name}"))
                .collect();
            let place = if remotes.is_empty() {
                String::new()
            } else {
                format!(" em {}", remotes.join(" e "))
            };
            format!("{title} ({id}){place}")
        })
        .collect();
    let mut line = format!(
        "aviso: outras threads têm turno aberto neste checkout e as mudanças podem se cruzar: {}",
        shown.join(", ")
    );
    if let Some(more) = threads
        .len()
        .checked_sub(SHOWN_CHECKOUT_THREADS)
        .filter(|more| *more > 0)
    {
        let _ = write!(line, " e mais {more}");
    }
    line
}

/// O aviso do sync do checkout depois do turno do agente.
fn sync_warning(warning: &SyncWarning) -> String {
    match warning {
        SyncWarning::NotWritable { reason } => format!("o checkout não aceita escrita: {reason}"),
        SyncWarning::RepositoryNotWritable { reason, .. } => {
            format!("um repositório do checkout não aceita escrita: {reason}")
        }
        SyncWarning::Postponed { path, reason, .. } => {
            format!("{} ficou para o próximo sync: {reason}", path.display())
        }
        SyncWarning::RepositorySkipped { reason, .. } => {
            format!("um repositório do checkout ficou fora do sync: {reason}")
        }
    }
}

/// O resultado do turno em JSON: thread, turno, estado, motivo de parada ou falha e uso.
fn result(turn: &Turn) -> Value {
    let (stop_reason, failure) = ending(&turn.state);
    json!({
        "thread": turn.thread_id.to_string(),
        "turn": turn.id.to_string(),
        "state": turn.state.as_str(),
        "stop_reason": stop_reason,
        "failure": failure,
        "usage": turn.usage.map(usage),
    })
}

/// O motivo de parada de um turno concluído e a falha de um turno `failed`, em JSON.
pub fn ending(state: &TurnState) -> (Option<&'static str>, Option<Value>) {
    match state {
        TurnState::Completed { stop } => (Some(stop.as_str()), None),
        TurnState::Failed {
            category,
            message,
            resume_at,
        } => (
            None,
            Some(json!({
                "category": category.as_str(),
                "message": message,
                "resume_at": resume_at.map(Timestamp::as_millis),
            })),
        ),
        _ => (None, None),
    }
}

/// O uso de tokens em JSON, com as duas parcelas da gravação de cache ao lado do total; num turno
/// gravado antes delas, as parcelas saem `null`.
pub fn usage(usage: TokenUsage) -> Value {
    let split = usage.cache_write_split;
    json!({
        "input": usage.input,
        "output": usage.output,
        "cache_read": usage.cache_read,
        "cache_write": usage.cache_write,
        "cache_write_5m": split.map(|split| split.five_minutes),
        "cache_write_1h": split.map(|split| split.one_hour),
    })
}

#[cfg(test)]
#[path = "output_tests.rs"]
mod tests;
