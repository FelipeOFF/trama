//! The thread's inline terminals (#146) in the view: the ones the transcript shows, the blocks
//! that hold them, the view's subscription to each, and the composer bar's menu of them.

use std::collections::HashMap;
use std::rc::Rc;

use editor::display_map::{BlockContext, CustomBlockId};
use gpui::{Entity, Focusable as _, Subscription, WeakEntity};
use ui::prelude::*;
use ui::{ContextMenu, PopoverMenu, PopoverMenuHandle};

use super::{AVATAR_SIZE, ThreadView};
use crate::mention_picker::{EXISTING_TERMINALS, NEW_TERMINAL, TerminalChoice};
use crate::terminal::{
    HEADER_CENTER, InlineTerminal, InlineTerminalEvent, RUNNING_TERMINALS, Switcher, TERMINAL_ROWS,
    ThreadTerminals,
};
use trama_runtime::TerminalId;

/// Rows of the transcript an inline terminal takes: its screen, its header and the padding.
pub(super) const TERMINAL_BLOCK_ROWS: u32 = TERMINAL_ROWS as u32 + 1;
/// Rows of the transcript a folded terminal takes: its header and the padding.
pub(super) const FOLDED_TERMINAL_BLOCK_ROWS: u32 = 2;

pub(super) type TerminalBlocks = HashMap<TerminalId, (CustomBlockId, u32)>;

/// The view's side of the thread's terminals.
pub(super) struct TranscriptTerminals {
    entity: Entity<ThreadTerminals>,
    /// The terminals the transcript shows, in order.
    inline: Vec<TerminalId>,
    /// The transcript's block and row offset of each terminal it shows.
    blocks: TerminalBlocks,
    /// The view's subscription to the events of each open terminal.
    events: HashMap<TerminalId, Subscription>,
    /// The composer bar's menu of the running terminals.
    menu: PopoverMenuHandle<ContextMenu>,
}

impl TranscriptTerminals {
    pub(super) fn new(entity: Entity<ThreadTerminals>) -> Self {
        Self {
            entity,
            inline: Vec::new(),
            blocks: HashMap::new(),
            events: HashMap::new(),
            menu: PopoverMenuHandle::default(),
        }
    }

    pub(super) const fn entity(&self) -> &Entity<ThreadTerminals> {
        &self.entity
    }

    /// Whether the transcript shows the terminal.
    pub(super) fn shows_inline(&self, id: TerminalId) -> bool {
        self.inline.contains(&id)
    }

    /// Takes the terminals the transcript shows now; whether they changed.
    pub(super) fn set_inline(&mut self, inline: Vec<TerminalId>) -> bool {
        if inline == self.inline {
            return false;
        }
        self.inline = inline;
        true
    }

    /// Whether the view follows the terminal's events.
    pub(super) fn watches(&self, id: TerminalId) -> bool {
        self.events.contains_key(&id)
    }

    pub(super) fn watch(&mut self, id: TerminalId, subscription: Subscription) {
        self.events.insert(id, subscription);
    }

    /// Stops following the terminals that are no longer open.
    pub(super) fn forget_closed(&mut self, open: &[TerminalId]) {
        self.events.retain(|id, _| open.contains(id));
    }

    /// The transcript's block and the terminal's row within it.
    pub(super) fn block(&self, id: TerminalId) -> Option<(CustomBlockId, u32)> {
        self.blocks.get(&id).copied()
    }

    pub(super) fn set_blocks(&mut self, blocks: TerminalBlocks) {
        self.blocks = blocks;
    }
}

impl ThreadView {
    /// The thread's inline terminals (#146).
    pub const fn terminals(&self) -> &Entity<ThreadTerminals> {
        self.terminals.entity()
    }

    /// Opens a shell in the transcript ("Create Inline Terminal", or `!` at the start of a
    /// composer line), which takes the focus once it runs.
    pub fn open_terminal(&mut self, cx: &mut Context<Self>) {
        self.open_terminal_in(None, cx);
    }

    /// Opens a shell in the folder of one of the thread's projects (#174), as "New Terminal" of
    /// `@terminal:` does; `None` is the thread's checkout.
    pub fn open_terminal_in(
        &mut self,
        project: Option<std::path::PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.thread_menu = None;
        self.terminals
            .entity
            .update(cx, |terminals, cx| terminals.open_in(project, cx));
        cx.notify();
    }

    /// Follows the thread's terminals: the transcript shows the inline ones, and the focus goes
    /// back to the composer when one releases it.
    pub(super) fn sync_terminals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminals.menu.is_deployed()
            && self.terminals.entity.read(cx).running(cx).is_empty()
        {
            self.terminals.menu.hide(cx);
        }
        let terminals = self.terminals.entity.read(cx);
        let all: Vec<Entity<InlineTerminal>> = terminals.all().to_vec();
        let inline: Vec<TerminalId> = terminals
            .inline(cx)
            .iter()
            .map(|terminal| terminal.read(cx).id())
            .collect();
        let open: Vec<TerminalId> = all.iter().map(|terminal| terminal.read(cx).id()).collect();
        self.terminals.forget_closed(&open);
        for terminal in all {
            let id = terminal.read(cx).id();
            if self.terminals.shows_inline(id)
                && !inline.contains(&id)
                && terminal.focus_handle(cx).is_focused(window)
            {
                self.focus_composer(window, cx);
            }
            if self.terminals.watches(id) {
                continue;
            }
            let switcher = Self::terminal_switcher(cx);
            terminal.update(cx, |terminal, _| terminal.set_switcher(switcher));
            let subscription =
                cx.subscribe_in(
                    &terminal,
                    window,
                    |this, _, event, window, cx| match event {
                        InlineTerminalEvent::Released => {
                            window.focus(&this.editor.focus_handle(cx), cx);
                            cx.notify();
                        }
                        InlineTerminalEvent::FoldChanged => {
                            this.rendered = None;
                            this.render_markdown(window, cx);
                            cx.notify();
                        }
                    },
                );
            self.terminals.watch(id, subscription);
        }
        if self.terminals.set_inline(inline) {
            self.rendered = None;
            self.render_markdown(window, cx);
        }
        cx.notify();
    }

    /// Whether the composer bar's menu of the thread's terminals is open.
    pub fn terminal_menu_open(&self) -> bool {
        self.terminals.menu.is_deployed()
    }

    /// Opens or closes the composer bar's menu of the thread's terminals.
    pub fn toggle_terminal_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.terminals.menu.toggle(window, cx);
    }

    /// "Bring Inline": the terminal comes back to the transcript and takes the focus.
    pub fn bring_terminal_inline(
        &mut self,
        id: TerminalId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.terminals.entity.update(cx, |terminals, cx| {
            terminals.set_background(id, false, cx);
        });
        self.sync_terminals(window, cx);
        self.focus_terminal(id, window, cx);
    }

    /// "Scroll to Terminal": the transcript shows the terminal, which takes the focus.
    pub fn focus_terminal(&mut self, id: TerminalId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((block, offset)) = self.terminals.block(id)
            && let Some(terminal) = self.terminals.entity.read(cx).terminal(id, cx)
        {
            self.editor.update(cx, |editor, cx| {
                if let Some(row) = editor.row_for_block(block, cx) {
                    let mut position = editor.scroll_position(cx);
                    position.y = f64::from(row.0 + offset);
                    editor.set_scroll_position(position, window, cx);
                }
            });
            window.focus(&terminal.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// "Stop Process".
    pub fn stop_terminal(&mut self, id: TerminalId, cx: &mut Context<Self>) {
        self.terminals.entity.read(cx).stop(id);
    }

    /// "Stop All Terminals".
    pub fn stop_all_terminals(&mut self, cx: &mut Context<Self>) {
        self.terminals.entity.read(cx).stop_all();
    }

    /// The composer bar's button of the thread's running terminals, with their menu: "Running
    /// Terminals", each with "Bring Inline" or "Scroll to Terminal" and "Stop Process", and
    /// "Stop All Terminals". The agent's background commands (#175) come with their command,
    /// "Spawned by the agent" and "Stop Process". Without a running terminal, the bar has no
    /// button.
    pub(super) fn render_terminals_button(&self, cx: &Context<Self>) -> AnyElement {
        let running = self.terminals.entity.read(cx).running(cx);
        if running.is_empty() {
            return gpui::Empty.into_any_element();
        }
        let button = Button::new("background-terminals-button", running.len().to_string())
            .start_icon(Icon::new(IconName::Terminal).size(IconSize::Small))
            .size(ButtonSize::Compact);
        let view = cx.entity().downgrade();
        let terminals = self.terminals.entity.downgrade();
        div()
            .debug_selector(|| "background-terminals-button".to_owned())
            .child(
                PopoverMenu::new("background-terminals-popover")
                    .anchor(gpui::Anchor::BottomRight)
                    .attach(gpui::Anchor::TopRight)
                    .with_handle(self.terminals.menu.clone())
                    .menu(move |window, cx| {
                        let running = terminals.upgrade()?.read(cx).running(cx);
                        (!running.is_empty())
                            .then(|| Self::build_terminal_menu(&running, &view, window, cx))
                    })
                    .trigger_with_tooltip(button, ui::Tooltip::text("Background Terminals")),
            )
            .into_any_element()
    }

    fn build_terminal_menu(
        running: &[trama_runtime::TerminalInfo],
        view: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<ContextMenu> {
        ContextMenu::build(window, cx, |mut menu, _, _| {
            menu = menu.header(RUNNING_TERMINALS);
            for info in running {
                let id = info.id;
                let dir = info.dir.file_name().unwrap_or_default().to_string_lossy();
                let (title, spawned) = match &info.agent {
                    Some(agent) => (
                        format!("{} — {dir}", first_line(&agent.command)),
                        Some(SPAWNED_BY_AGENT),
                    ),
                    None => (format!("{} — {dir}", info.title), None),
                };
                menu = menu.custom_row(move |_, _| {
                    h_flex()
                        .debug_selector(move || format!("background-terminal-{id}"))
                        .gap_1p5()
                        .child(
                            Icon::new(IconName::Terminal)
                                .size(IconSize::XSmall)
                                .color(Color::Muted),
                        )
                        .child(
                            Label::new(title.clone())
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        )
                        .children(spawned.map(|spawned| {
                            div()
                                .debug_selector(move || format!("background-terminal-{id}-agent"))
                                .child(
                                    Label::new(spawned)
                                        .size(LabelSize::XSmall)
                                        .color(Color::Muted),
                                )
                        }))
                        .into_any_element()
                });
                let thread_view = view.clone();
                if info.agent.is_some() {
                    menu = menu.custom_entry(
                        move |_, _| {
                            Self::terminal_menu_label(format!("stop-process-{id}"), "Stop Process")
                        },
                        move |_, cx| {
                            thread_view
                                .update(cx, |this, cx| this.stop_terminal(id, cx))
                                .ok();
                        },
                    );
                    continue;
                }
                let (action, label) = if info.background {
                    ("bring-inline", "Bring Inline")
                } else {
                    ("scroll-to-terminal", "Scroll to Terminal")
                };
                let background = info.background;
                menu = menu.custom_entry(
                    move |_, _| Self::terminal_menu_label(format!("{action}-{id}"), label),
                    move |window, cx| {
                        thread_view
                            .update(cx, |this, cx| {
                                if background {
                                    this.bring_terminal_inline(id, window, cx);
                                } else {
                                    this.focus_terminal(id, window, cx);
                                }
                            })
                            .ok();
                    },
                );
                let thread_view = view.clone();
                menu = menu.custom_entry(
                    move |_, _| {
                        Self::terminal_menu_label(format!("stop-process-{id}"), "Stop Process")
                    },
                    move |_, cx| {
                        thread_view
                            .update(cx, |this, cx| this.stop_terminal(id, cx))
                            .ok();
                    },
                );
            }
            let view = view.clone();
            menu.separator().custom_entry(
                |_, _| {
                    Self::terminal_menu_label("stop-all-terminals".to_owned(), "Stop All Terminals")
                },
                move |_, cx| {
                    view.update(cx, Self::stop_all_terminals).ok();
                },
            )
        })
    }

    /// What "Switch Terminal" (⇄) of a terminal's header opens, as the reference's terminal and
    /// project menu (`build_terminal_switcher_menu`): "New Terminal" with the thread's projects,
    /// each opening a shell in its folder, and "Existing Terminals" with the thread's other
    /// terminals, each brought inline with the focus.
    fn terminal_switcher(cx: &Context<Self>) -> Switcher {
        let view = cx.entity().downgrade();
        Rc::new(move |current, window, cx| {
            let (projects, terminals) = view
                .read_with(cx, |this, cx| {
                    let terminals: Vec<TerminalChoice> = this
                        .terminal_choices(cx)
                        .into_iter()
                        .filter(|terminal| terminal.id != current)
                        .collect();
                    (this.project_choices(cx), terminals)
                })
                .unwrap_or_default();
            let view = view.clone();
            ContextMenu::build(window, cx, move |mut menu, _, _| {
                menu = menu.header(NEW_TERMINAL);
                for project in projects {
                    let view = view.clone();
                    let selector = format!("switch-new-terminal-{}", project.label);
                    let label = project.label.clone();
                    menu = menu.custom_entry(
                        move |_, _| Self::switcher_label(selector.clone(), label.clone()),
                        move |_, cx| {
                            let dir = project.dir.clone();
                            view.update(cx, |this, cx| this.open_terminal_in(dir, cx))
                                .ok();
                        },
                    );
                }
                if !terminals.is_empty() {
                    menu = menu.separator().header(EXISTING_TERMINALS);
                }
                for terminal in terminals {
                    let view = view.clone();
                    let id = terminal.id;
                    let selector = format!("switch-terminal-{id}");
                    menu = menu.custom_entry(
                        move |_, _| Self::switcher_label(selector.clone(), terminal.label.clone()),
                        move |window, cx| {
                            view.update(cx, |this, cx| {
                                this.bring_terminal_inline(id, window, cx);
                            })
                            .ok();
                        },
                    );
                }
                menu
            })
        })
    }

    fn switcher_label(selector: String, label: String) -> AnyElement {
        div()
            .debug_selector(move || selector)
            .child(Label::new(label).size(LabelSize::Small))
            .into_any_element()
    }

    fn terminal_menu_label(selector: String, label: &'static str) -> AnyElement {
        div()
            .debug_selector(move || selector)
            .child(Label::new(label).size(LabelSize::Small))
            .into_any_element()
    }
}

/// What the menu says of a terminal the agent started (#175), as the reference's.
pub const SPAWNED_BY_AGENT: &str = "Spawned by the agent";

/// The first line of a command, for a row of one line.
fn first_line(command: &str) -> &str {
    command.lines().next().unwrap_or_default()
}

/// The transcript's block of an inline terminal, with the person's avatar in the gutter beside
/// the card's header when the avatar is given.
pub(super) fn render_terminal(
    terminal: &Entity<InlineTerminal>,
    avatar: Option<Div>,
    cx: &mut BlockContext,
) -> AnyElement {
    let top = cx.line_height / 4.;
    // A fixed block takes its content's width; the terminal takes the transcript's.
    div()
        .relative()
        .w(cx.max_width)
        .h_full()
        .pl(cx.margins.gutter.full_width())
        .pr_4()
        .py(top)
        .when_some(avatar, |block, avatar| {
            block.child(avatar.top(top + px(HEADER_CENTER) - AVATAR_SIZE / 2.))
        })
        .child(div().size_full().child(terminal.clone()))
        .into_any_element()
}
