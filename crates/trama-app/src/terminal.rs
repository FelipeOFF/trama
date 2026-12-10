//! The inline terminals of a thread (#146, L35), as the reference's.
//!
//! The person opens a shell in the transcript with "Create Inline Terminal" or a `!` at the start
//! of a composer line, and it takes what she types while it has the focus.
//!
//! The shell runs in the runtime, on its pty ([`trama_runtime::Runtime::open_terminal`]); the app
//! keeps an emulator per terminal, fed by the terminal's output, and draws its screen. A terminal
//! can go to the background, out of the transcript, and come back inline from the composer bar's
//! "Background Terminals" menu, which also stops one or all of them.
//!
//! ⎋ goes to the program when it owns the screen (an alternate screen, as a pager or an editor
//! uses); otherwise it hands the focus back to the composer, as the reference's
//! `TerminalEscape`.

use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use alacritty_terminal::event::{Event as TermEvent, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color as AnsiColor, Processor, Rgb};
use gpui::{
    Bounds, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, HighlightStyle, Hsla,
    KeystrokeEvent, StyledText, Subscription, Task, canvas, font, rgb,
};
use tokio::sync::broadcast::error::RecvError;
use trama_core::ThreadId;
use trama_runtime::{InstanceEvent, TerminalId, TerminalInfo, TerminalSize};
use ui::prelude::*;
use ui::{ContextMenu, PopoverMenu};

use crate::host::Host;
use crate::style::{self, color};

/// The rows of the screen an inline terminal shows.
pub const TERMINAL_ROWS: u16 = 12;
/// The columns a terminal starts with, until its view measures its width.
const START_COLUMNS: u16 = 80;
/// The height of a row of the screen.
const ROW_HEIGHT: f32 = 18.0;
const FONT: &str = ".ZedMono";
const FONT_SIZE: f32 = 13.0;
/// The horizontal padding of the screen inside its card.
const SCREEN_PADDING: f32 = 12.0;
/// The reference's texts of the card's header (#174).
pub const SWITCH_TERMINAL: &str = "Switch Terminal";
pub const SEND_TO_BACKGROUND: &str = "Send to Background";
pub const SEND_TO_BACKGROUND_DETAIL: &str =
    "Keep this terminal running and free the interactive slot for a new terminal.";
pub const LEAVE_TERMINAL: &str = "Leave Terminal";
pub const FOCUS_TERMINAL: &str = "Focus Terminal";
/// The height of the card's header.
const HEADER_HEIGHT: f32 = ROW_HEIGHT + 6.0;
/// How far below the card's top the middle of its header is: the border, the padding and half
/// the header.
pub const HEADER_CENTER: f32 = 1.0 + 4.0 + HEADER_HEIGHT / 2.0;

/// What the sidebar says of a thread with terminals in the background, as the reference's
/// "1 background terminal running".
pub fn background_label(count: usize) -> String {
    let noun = if count == 1 { "terminal" } else { "terminals" };
    format!("{count} background {noun} running")
}

/// The keys whose bytes do not depend on the modifiers.
const NAMED_KEYS: [(&str, &[u8]); 8] = [
    ("enter", b"\r"),
    ("escape", b"\x1b"),
    ("delete", b"\x1b[3~"),
    ("home", b"\x1b[H"),
    ("end", b"\x1b[F"),
    ("pageup", b"\x1b[5~"),
    ("pagedown", b"\x1b[6~"),
    ("tab", b"\t"),
];

/// The arrows and the final letter of their sequence.
const ARROWS: [(&str, char); 4] = [("up", 'A'), ("down", 'B'), ("right", 'C'), ("left", 'D')];

/// The bytes a keystroke sends to the program, as a terminal sends them; `None` for a keystroke
/// a terminal does not send, such as ⌘ ones. `app_cursor` is the program's cursor-keys mode.
pub fn keystroke_bytes(keystroke: &gpui::Keystroke, app_cursor: bool) -> Option<Vec<u8>> {
    let modifiers = &keystroke.modifiers;
    if modifiers.platform || modifiers.function {
        return None;
    }
    let key = keystroke.key.as_str();
    special_key(key, *modifiers, app_cursor).or_else(|| {
        if modifiers.control {
            control_byte(key).map(|byte| vec![byte])
        } else {
            typed_text(keystroke).map(String::into_bytes)
        }
    })
}

/// The bytes of a key that types no text, such as ↩, ⇥ or an arrow.
fn special_key(key: &str, modifiers: gpui::Modifiers, app_cursor: bool) -> Option<Vec<u8>> {
    match key {
        "backspace" if modifiers.alt => return Some(b"\x1b\x7f".to_vec()),
        "backspace" => return Some(vec![0x7f]),
        "tab" if modifiers.shift => return Some(b"\x1b[Z".to_vec()),
        _ => {}
    }
    if let Some((_, bytes)) = NAMED_KEYS.iter().find(|(name, _)| *name == key) {
        return Some(bytes.to_vec());
    }
    let (_, letter) = ARROWS.iter().find(|(name, _)| *name == key)?;
    let prefix = if app_cursor { "\x1bO" } else { "\x1b[" };
    Some(format!("{prefix}{letter}").into_bytes())
}

/// The control byte of a key typed with Ctrl.
fn control_byte(key: &str) -> Option<u8> {
    match key {
        "space" | "@" | "2" => Some(0),
        "[" => Some(0x1b),
        "\\" => Some(0x1c),
        "]" => Some(0x1d),
        _ => {
            let mut chars = key.chars();
            match (chars.next(), chars.next()) {
                (Some(letter @ 'a'..='z'), None) => Some(letter as u8 - b'a' + 1),
                _ => None,
            }
        }
    }
}

/// The text a keystroke types.
fn typed_text(keystroke: &gpui::Keystroke) -> Option<String> {
    let key = keystroke.key.as_str();
    match &keystroke.key_char {
        Some(text) => Some(text.clone()),
        None if key == "space" => Some(" ".to_owned()),
        None if key.chars().count() == 1 => Some(key.to_owned()),
        None => None,
    }
}

/// What the emulator asks the terminal to answer, such as the cursor's position.
#[derive(Clone, Default)]
struct Replies(Arc<Mutex<Vec<String>>>);

impl EventListener for Replies {
    fn send_event(&self, event: TermEvent) {
        if let TermEvent::PtyWrite(text) = event {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(text);
        }
    }
}

#[derive(Clone, Copy)]
struct Size {
    columns: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

/// The emulator of a terminal: the screen its output draws.
struct Emulator {
    term: Term<Replies>,
    parser: Processor,
    replies: Replies,
}

/// A row of the screen: its text and the colors of its runs.
#[derive(Debug, Clone, PartialEq)]
struct Row {
    text: String,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
}

impl Emulator {
    fn new(size: TerminalSize) -> Self {
        let replies = Replies::default();
        let term = Term::new(Config::default(), &dimensions(size), replies.clone());
        Self {
            term,
            parser: Processor::new(),
            replies,
        }
    }

    /// Reads the output, and returns what the program asked the terminal to answer.
    fn advance(&mut self, bytes: &[u8]) -> Vec<String> {
        self.parser.advance(&mut self.term, bytes);
        std::mem::take(
            &mut *self
                .replies
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    fn resize(&mut self, size: TerminalSize) {
        self.term.resize(dimensions(size));
    }

    fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    /// The rows of the screen, with the cursor marked when it shows.
    fn rows(&self, cursor: bool) -> Vec<Row> {
        let grid = self.term.grid();
        let at = grid.cursor.point;
        let show_cursor = cursor && self.mode().contains(TermMode::SHOW_CURSOR);
        (0..grid.screen_lines())
            .map(|line| {
                let line = Line(i32::try_from(line).unwrap_or(i32::MAX));
                let mut text = String::new();
                let mut highlights = Vec::new();
                for column in 0..grid.columns() {
                    let cell = &grid[Point::new(line, Column(column))];
                    if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                        continue;
                    }
                    let start = text.len();
                    text.push(if cell.c == '\0' { ' ' } else { cell.c });
                    let here = show_cursor && at.line == line && at.column.0 == column;
                    let mut style = HighlightStyle {
                        color: ansi_color(cell.fg),
                        ..HighlightStyle::default()
                    };
                    if cell.flags.contains(Flags::DIM) && style.color.is_none() {
                        style.color = Some(color(style::TEXT_MUTED));
                    }
                    if cell.flags.contains(Flags::BOLD) {
                        style.font_weight = Some(FontWeight::BOLD);
                    }
                    if here {
                        style.background_color = Some(color(style::TEXT));
                        style.color = Some(color(style::TERMINAL_BACKGROUND));
                    }
                    if style != HighlightStyle::default() {
                        push_run(&mut highlights, start..text.len(), style);
                    }
                }
                let kept = text.trim_end().len().max(
                    highlights
                        .iter()
                        .filter(|(_, style)| style.background_color.is_some())
                        .map(|(range, _)| range.end)
                        .max()
                        .unwrap_or(0),
                );
                text.truncate(kept);
                highlights.retain(|(range, _)| range.start < kept);
                for (range, _) in &mut highlights {
                    range.end = range.end.min(kept);
                }
                Row { text, highlights }
            })
            .collect()
    }
}

fn dimensions(size: TerminalSize) -> Size {
    Size {
        columns: usize::from(size.columns.max(2)),
        rows: usize::from(size.rows.max(1)),
    }
}

/// Joins the run to the last one when it has the same style.
fn push_run(
    highlights: &mut Vec<(Range<usize>, HighlightStyle)>,
    range: Range<usize>,
    style: HighlightStyle,
) {
    if let Some((last, last_style)) = highlights.last_mut()
        && last.end == range.start
        && *last_style == style
    {
        last.end = range.end;
        return;
    }
    highlights.push((range, style));
}

/// The ANSI palette, in the theme's tones; `None` for the default foreground.
fn ansi_color(ansi: AnsiColor) -> Option<Hsla> {
    const PALETTE: [u32; 16] = [
        0x003f_4451,
        0x00e0_6c75,
        0x0098_c379,
        0x00e5_c07b,
        0x0061_afef,
        0x00c6_78dd,
        0x0056_b6c2,
        0x00de_e0e2,
        0x005c_6370,
        0x00ff_7a85,
        0x00b5_e890,
        0x00ff_d68a,
        0x0080_c8ff,
        0x00de_8ff0,
        0x0072_d4e0,
        0x00ff_ffff,
    ];
    let indexed = |index: u8| -> Option<Hsla> {
        match index {
            0..=15 => Some(color(PALETTE[usize::from(index)])),
            16..=231 => {
                let index = index - 16;
                let level = |value: u8| if value == 0 { 0 } else { 55 + value * 40 };
                Some(rgb_color(Rgb {
                    r: level(index / 36),
                    g: level((index / 6) % 6),
                    b: level(index % 6),
                }))
            }
            _ => {
                let gray = 8 + (index - 232) * 10;
                Some(rgb_color(Rgb {
                    r: gray,
                    g: gray,
                    b: gray,
                }))
            }
        }
    };
    match ansi {
        AnsiColor::Named(named) => {
            let index = named as usize;
            u8::try_from(index)
                .ok()
                .filter(|index| *index < 16)
                .and_then(indexed)
        }
        AnsiColor::Indexed(index) => indexed(index),
        AnsiColor::Spec(spec) => Some(rgb_color(spec)),
    }
}

fn rgb_color(spec: Rgb) -> Hsla {
    rgb(u32::from(spec.r) << 16 | u32::from(spec.g) << 8 | u32::from(spec.b)).into()
}

/// What an inline terminal tells its thread's view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineTerminalEvent {
    /// ⎋ with the program not owning the screen: the focus goes back to the composer.
    Released,
    /// The screen was folded under the header or unfolded, which changes the card's height.
    FoldChanged,
}

/// Builds the menu of "Switch Terminal" for the terminal.
pub type Switcher = Rc<dyn Fn(TerminalId, &mut Window, &mut App) -> Entity<ContextMenu>>;

/// A terminal of the thread in the app: its emulator, fed by its output, and its card.
pub struct InlineTerminal {
    host: Arc<Host>,
    info: TerminalInfo,
    emulator: Emulator,
    focus: FocusHandle,
    /// Whether the card shows its header alone.
    folded: bool,
    switcher: Option<Switcher>,
    _output: Task<()>,
    _keys: Subscription,
}

impl EventEmitter<InlineTerminalEvent> for InlineTerminal {}

impl Focusable for InlineTerminal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl std::fmt::Debug for InlineTerminal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InlineTerminal")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

impl InlineTerminal {
    fn new(host: Arc<Host>, info: TerminalInfo, cx: &mut Context<Self>) -> Self {
        let mut emulator = Emulator::new(info.size);
        let output = host.runtime().terminal_output(info.id);
        if let Some(output) = &output {
            for reply in emulator.advance(&output.written) {
                host.runtime().write_terminal(info.id, reply.as_bytes());
            }
        }
        let focus = cx.focus_handle();
        let keys = {
            let focus = focus.clone();
            let this = cx.entity().downgrade();
            cx.intercept_keystrokes(move |event, window, cx| {
                if !focus.is_focused(window) {
                    return;
                }
                this.update(cx, |terminal, cx| terminal.key(event, cx)).ok();
            })
        };
        let task = cx.spawn(async move |this, cx| {
            let Some(output) = output else {
                return;
            };
            let mut position = output.position;
            let mut receiver = output.receiver;
            loop {
                match receiver.recv().await {
                    Ok(chunk) => {
                        position += chunk.len();
                        if this
                            .update(cx, |terminal, cx| terminal.advance(&chunk, cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(_)) => {
                        let Ok(Some(output)) = this.update(cx, |terminal, cx| {
                            let output =
                                terminal.host.runtime().terminal_output(terminal.info.id)?;
                            let replay_start = output.position - output.written.len();
                            if position < replay_start {
                                terminal.emulator = Emulator::new(terminal.info.size);
                            }
                            terminal.advance(
                                &output.written[position.saturating_sub(replay_start)..],
                                cx,
                            );
                            Some(output)
                        }) else {
                            break;
                        };
                        position = output.position;
                        receiver = output.receiver;
                    }
                    Err(RecvError::Closed) => break,
                }
            }
        });
        Self {
            host,
            info,
            emulator,
            focus,
            folded: false,
            switcher: None,
            _output: task,
            _keys: keys,
        }
    }

    /// The view of a terminal outside a thread, as an agent's sign-in (L194).
    pub fn for_terminal(host: Arc<Host>, info: TerminalInfo, cx: &mut Context<Self>) -> Self {
        Self::new(host, info, cx)
    }

    pub const fn info(&self) -> &TerminalInfo {
        &self.info
    }

    pub const fn id(&self) -> TerminalId {
        self.info.id
    }

    /// The text of the screen, a row per line, without the trailing blanks.
    pub fn screen_text(&self) -> String {
        let rows: Vec<String> = self
            .emulator
            .rows(false)
            .into_iter()
            .map(|row| row.text)
            .collect();
        rows.join("\n").trim_end().to_owned()
    }

    /// The color the screen draws the text of the row from the column with, if it is not the
    /// default one.
    pub fn color_at(&self, row: usize, column: usize) -> Option<Hsla> {
        let row = self.emulator.rows(false).into_iter().nth(row)?;
        let at = row.text.char_indices().nth(column)?.0;
        row.highlights
            .iter()
            .find(|(range, _)| range.contains(&at))
            .and_then(|(_, style)| style.color)
    }

    /// Writes the bytes to the program, as typed.
    pub fn write(&self, bytes: &[u8]) {
        self.host.runtime().write_terminal(self.info.id, bytes);
    }

    fn advance(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        for reply in self.emulator.advance(bytes) {
            self.write(reply.as_bytes());
        }
        cx.notify();
    }

    /// Gives the terminal the size its view has room for.
    pub fn resize(&mut self, size: TerminalSize, cx: &mut Context<Self>) {
        if size == self.info.size {
            return;
        }
        self.info.size = size;
        self.emulator.resize(size);
        self.host.runtime().resize_terminal(self.info.id, size);
        cx.notify();
    }

    fn update_info(&mut self, info: TerminalInfo, cx: &mut Context<Self>) {
        // The view's own size wins over the registry's, which may lag behind a resize.
        let mut info = info;
        info.size = self.info.size;
        if info != self.info {
            self.info = info;
            cx.notify();
        }
    }

    fn key(&self, event: &KeystrokeEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let mode = self.emulator.mode();
        if keystroke.modifiers.platform {
            if keystroke.key == "v"
                && let Some(text) = cx.read_from_clipboard().and_then(|item| item.text())
            {
                self.paste(&text, mode);
                cx.stop_propagation();
            }
            return;
        }
        if keystroke.key == "escape"
            && !keystroke.modifiers.modified()
            && !mode.contains(TermMode::ALT_SCREEN)
        {
            cx.emit(InlineTerminalEvent::Released);
            cx.stop_propagation();
            return;
        }
        if let Some(bytes) = keystroke_bytes(keystroke, mode.contains(TermMode::APP_CURSOR)) {
            self.write(&bytes);
            cx.stop_propagation();
        }
    }

    fn paste(&self, text: &str, mode: TermMode) {
        let bytes = if mode.contains(TermMode::BRACKETED_PASTE) {
            format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', ""))
        } else {
            text.replace("\r\n", "\r").replace('\n', "\r")
        };
        self.write(bytes.as_bytes());
    }

    /// The card's header, as the reference's: the shell's name in italics with the chevron that
    /// folds the screen, and "Switch Terminal" (⇄) on the left; "Send to Background" and the
    /// "esc" badge on the right.
    fn render_header(&self, focused: bool, cx: &Context<Self>) -> impl IntoElement {
        let id = self.info.id;
        let running = self.info.running;
        let status = if running {
            None
        } else {
            Some(match self.info.exit_code {
                Some(code) => format!("exited with {code}"),
                None => "stopped".to_owned(),
            })
        };
        let chevron = if self.folded {
            IconName::ChevronRight
        } else {
            IconName::ChevronDown
        };
        h_flex()
            .id(SharedString::from(format!("terminal-header-{id}")))
            .debug_selector(move || format!("terminal-header-controls-{id}"))
            .h(px(HEADER_HEIGHT))
            .justify_between()
            .gap_2()
            .child(
                h_flex()
                    .gap_1p5()
                    .min_w_0()
                    .child(
                        h_flex()
                            .id(SharedString::from(format!("terminal-fold-{id}")))
                            .debug_selector(move || format!("terminal-fold-{id}"))
                            .gap_0p5()
                            .cursor_pointer()
                            .child(
                                div()
                                    .italic()
                                    .text_color(color(style::TEXT_MUTED))
                                    .whitespace_nowrap()
                                    .child(self.info.title.clone()),
                            )
                            .child(
                                Icon::new(chevron)
                                    .size(IconSize::XSmall)
                                    .color(Color::Muted),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_fold(cx);
                            })),
                    )
                    .child(div().w_px().h(px(12.)).bg(color(style::BORDER)))
                    .child(self.render_switcher(cx))
                    .when_some(status, |this, status| {
                        this.child(
                            div()
                                .debug_selector(move || format!("terminal-ended-{id}"))
                                .text_color(color(style::TEXT_PLACEHOLDER))
                                .child(status),
                        )
                    }),
            )
            .child(
                h_flex()
                    .gap_1()
                    .when(running, |this| {
                        this.child(
                            div()
                                .debug_selector(move || format!("terminal-to-background-{id}"))
                                .child(
                                    IconButton::new(
                                        SharedString::from(format!("terminal-background-{id}")),
                                        IconName::TerminalAlt,
                                    )
                                    .icon_size(IconSize::XSmall)
                                    .icon_color(Color::Muted)
                                    .tooltip(|_, cx| {
                                        ui::Tooltip::with_meta(
                                            SEND_TO_BACKGROUND,
                                            None,
                                            SEND_TO_BACKGROUND_DETAIL,
                                            cx,
                                        )
                                    })
                                    .on_click(cx.listener(
                                        |this, _, _, _| {
                                            this.host
                                                .runtime()
                                                .set_terminal_background(this.info.id, true);
                                        },
                                    )),
                                ),
                        )
                    })
                    .child(self.render_escape_badge(focused, cx)),
            )
    }

    /// "Switch Terminal" (⇄): the menu of the thread's projects, to open a new terminal in one,
    /// and of its other terminals, which the view builds.
    fn render_switcher(&self, cx: &Context<Self>) -> AnyElement {
        let id = self.info.id;
        let button = IconButton::new(
            SharedString::from(format!("terminal-switch-button-{id}")),
            IconName::ArrowRightLeft,
        )
        .icon_size(IconSize::XSmall)
        .icon_color(Color::Muted);
        let Some(switcher) = self.switcher.clone() else {
            return button.into_any_element();
        };
        let this = cx.entity().downgrade();
        div()
            .debug_selector(move || format!("terminal-switch-{id}"))
            .child(
                PopoverMenu::new(SharedString::from(format!("terminal-switch-menu-{id}")))
                    .anchor(gpui::Anchor::TopLeft)
                    .menu(move |window, cx| {
                        this.upgrade()?;
                        Some(switcher(id, window, cx))
                    })
                    .trigger_with_tooltip(button, ui::Tooltip::text(SWITCH_TERMINAL)),
            )
            .into_any_element()
    }

    /// The "esc" badge: ⎋ hands the focus back to the composer ("Leave Terminal"); a click does
    /// the same, or gives the terminal the focus when it does not have it ("Focus Terminal").
    fn render_escape_badge(&self, focused: bool, cx: &Context<Self>) -> impl IntoElement {
        let id = self.info.id;
        let tooltip = if focused {
            LEAVE_TERMINAL
        } else {
            FOCUS_TERMINAL
        };
        div()
            .id(SharedString::from(format!("terminal-escape-{id}")))
            .debug_selector(move || format!("terminal-escape-{id}"))
            .px_1()
            .rounded_sm()
            .bg(color(style::ELEMENT_BACKGROUND))
            .cursor_pointer()
            .text_size(px(10.))
            .text_color(color(style::TEXT_MUTED))
            .child("esc")
            .tooltip(ui::Tooltip::text(tooltip))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    // The transcript's editor takes the focus on a press; the badge decides.
                    cx.stop_propagation();
                    window.prevent_default();
                    if this.focus.is_focused(window) {
                        cx.emit(InlineTerminalEvent::Released);
                    } else {
                        window.focus(&this.focus, cx);
                    }
                    cx.notify();
                }),
            )
    }

    /// Whether the card shows its header alone.
    pub const fn folded(&self) -> bool {
        self.folded
    }

    /// Folds the screen under the header, or unfolds it, as the reference's chevron.
    pub fn toggle_fold(&mut self, cx: &mut Context<Self>) {
        self.folded = !self.folded;
        cx.emit(InlineTerminalEvent::FoldChanged);
        cx.notify();
    }

    /// The menu "Switch Terminal" opens, which the thread's view builds.
    pub fn set_switcher(&mut self, switcher: Switcher) {
        self.switcher = Some(switcher);
    }
}

impl Render for InlineTerminal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = self.info.id;
        let focused = self.focus.is_focused(window);
        let rows = self.emulator.rows(focused);
        let this = cx.entity().downgrade();
        let cell = {
            let font_id = window.text_system().resolve_font(&font(FONT));
            window
                .text_system()
                .advance(font_id, px(FONT_SIZE), 'm')
                .map_or(px(8.), |size| size.width)
        };
        v_flex()
            .id(SharedString::from(format!("inline-terminal-{id}")))
            .debug_selector(move || format!("inline-terminal-{id}"))
            .track_focus(&self.focus)
            .key_context("InlineTerminal")
            .relative()
            .size_full()
            .px(px(SCREEN_PADDING))
            .py_1()
            .overflow_hidden()
            .rounded_md()
            .border_1()
            .border_color(if focused {
                color(style::ACCENT)
            } else {
                color(style::BORDER)
            })
            .bg(color(style::TERMINAL_BACKGROUND))
            .font_family(FONT)
            .text_size(px(FONT_SIZE))
            .cursor_text()
            .on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.focus, cx);
                cx.notify();
            }))
            .when(focused, |card| {
                card.child(
                    div()
                        .debug_selector(move || format!("terminal-focus-border-{id}"))
                        .absolute()
                        .inset_0(),
                )
            })
            .child(self.render_header(focused, cx))
            .when(!self.folded, |card| {
                card.child(
                    v_flex()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(
                            canvas(
                                move |bounds: Bounds<Pixels>, _, cx| {
                                    let width = f32::from(bounds.size.width);
                                    let columns = (width / f32::from(cell)).floor();
                                    // A width the layout has not measured yet changes nothing.
                                    if columns >= 2.0 {
                                        #[expect(
                                            clippy::cast_possible_truncation,
                                            clippy::cast_sign_loss,
                                            reason = "a positive count of cells, clamped below"
                                        )]
                                        let columns = columns.min(f32::from(u16::MAX)) as u16;
                                        this.update(cx, |terminal, cx| {
                                            terminal.resize(
                                                TerminalSize {
                                                    columns,
                                                    rows: TERMINAL_ROWS,
                                                },
                                                cx,
                                            );
                                        })
                                        .ok();
                                    }
                                },
                                |_, (), _, _| {},
                            )
                            .absolute()
                            .size_full(),
                        )
                        .children(rows.into_iter().enumerate().map(move |(index, row)| {
                            div()
                                .debug_selector(move || format!("terminal-{id}-row-{index}"))
                                .h(px(ROW_HEIGHT))
                                .whitespace_nowrap()
                                .text_color(color(style::TEXT))
                                .child(StyledText::new(row.text).with_highlights(row.highlights))
                        })),
                )
            })
    }
}

/// The terminals of a thread, as the runtime's registry has them, each with its emulator.
pub struct ThreadTerminals {
    host: Arc<Host>,
    thread: ThreadId,
    terminals: Vec<Entity<InlineTerminal>>,
    opening: usize,
    /// The failure to open the last terminal, for the view to show.
    error: Option<String>,
    _events: Task<()>,
}

/// What the terminals of a thread tell its view.
#[derive(Debug, Clone)]
pub enum ThreadTerminalsEvent {
    /// A terminal the person opened is ready, to take the focus.
    Opened(Entity<InlineTerminal>),
}

impl EventEmitter<ThreadTerminalsEvent> for ThreadTerminals {}

impl std::fmt::Debug for ThreadTerminals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThreadTerminals")
            .field("thread", &self.thread)
            .field("terminals", &self.terminals.len())
            .finish_non_exhaustive()
    }
}

impl ThreadTerminals {
    pub fn new(host: Arc<Host>, thread: ThreadId, cx: &mut Context<Self>) -> Self {
        let mut events = host.runtime().subscribe();
        let task = cx.spawn(async move |this, cx| {
            loop {
                let resync = match events.recv().await {
                    Ok(InstanceEvent::TerminalsChanged { thread: changed }) => changed == thread,
                    Ok(_) => false,
                    Err(RecvError::Lagged(_)) => true,
                    Err(RecvError::Closed) => break,
                };
                if resync && this.update(cx, Self::sync).is_err() {
                    break;
                }
            }
        });
        let mut this = Self {
            host,
            thread,
            terminals: Vec::new(),
            opening: 0,
            error: None,
            _events: task,
        };
        this.sync(cx);
        this
    }

    /// Reads the registry again: new terminals get an emulator, and the gone ones leave.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let infos = self.host.runtime().terminals(self.thread);
        self.terminals
            .retain(|terminal| infos.iter().any(|info| info.id == terminal.read(cx).id()));
        for info in infos {
            if let Some(terminal) = self.terminal(info.id, cx) {
                terminal.update(cx, |terminal, cx| terminal.update_info(info, cx));
            } else {
                let host = Arc::clone(&self.host);
                self.terminals
                    .push(cx.new(|cx| InlineTerminal::new(host, info, cx)));
            }
        }
        cx.notify();
    }

    /// Opens a shell in the thread's checkout ("Create Inline Terminal"), which takes the focus
    /// once it runs.
    pub fn open(&mut self, cx: &mut Context<Self>) {
        self.open_in(None, cx);
    }

    /// Opens a shell in the folder of one of the thread's projects ("New Terminal" of `@terminal:`
    /// and "Switch Terminal", #174), or in its checkout for `None`.
    pub fn open_in(&mut self, project: Option<PathBuf>, cx: &mut Context<Self>) {
        self.opening += 1;
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let size = TerminalSize {
            columns: START_COLUMNS,
            rows: TERMINAL_ROWS,
        };
        let opened = self.host.spawn(async move {
            runtime
                .open_terminal_in(thread, project.as_deref(), size)
                .await
        });
        cx.spawn(async move |this, cx| {
            let opened = opened.await;
            this.update(cx, |this, cx| {
                this.opening -= 1;
                match opened {
                    Ok(Ok(info)) => {
                        this.error = None;
                        this.sync(cx);
                        if let Some(terminal) = this.terminal(info.id, cx) {
                            cx.emit(ThreadTerminalsEvent::Opened(terminal));
                        }
                    }
                    Ok(Err(error)) => this.error = Some(error.to_string()),
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn terminal(&self, id: TerminalId, cx: &App) -> Option<Entity<InlineTerminal>> {
        self.terminals
            .iter()
            .find(|terminal| terminal.read(cx).id() == id)
            .cloned()
    }

    /// Every terminal of the thread, the oldest first.
    pub fn all(&self) -> &[Entity<InlineTerminal>] {
        &self.terminals
    }

    pub fn is_active(&self, cx: &App) -> bool {
        self.opening > 0
            || self
                .terminals
                .iter()
                .any(|terminal| terminal.read(cx).info().running)
    }

    /// The terminals the transcript shows: the ones not in the background.
    pub fn inline(&self, cx: &App) -> Vec<Entity<InlineTerminal>> {
        self.terminals
            .iter()
            .filter(|terminal| !terminal.read(cx).info().background)
            .cloned()
            .collect()
    }

    /// The terminals whose shell still runs, for the composer bar's menu.
    pub fn running(&self, cx: &App) -> Vec<TerminalInfo> {
        self.terminals
            .iter()
            .map(|terminal| terminal.read(cx).info().clone())
            .filter(|info| info.running)
            .collect()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Sends the terminal to the background, or brings it inline ("Bring Inline").
    pub fn set_background(&mut self, id: TerminalId, background: bool, cx: &mut Context<Self>) {
        self.host.runtime().set_terminal_background(id, background);
        self.sync(cx);
    }

    /// "Stop Process".
    pub fn stop(&self, id: TerminalId) {
        self.host.runtime().stop_terminal(id);
    }

    /// "Stop All Terminals".
    pub fn stop_all(&self) {
        self.host.runtime().stop_terminals(self.thread);
    }
}
