//! The tags in the sidebar (#145, L27), as the reference's `QuickTagMenu`, tag picker and tag
//! manager.
//!
//! The thread's menu has a row of dots: the favorite tags of `thread_list.favorite_tags` (#158), in
//! their order, each applying or taking off its tag, or, while the setting is unset, the eight
//! color shortcuts, each applying or taking off the tag it keeps, which the first click chooses as
//! the reference: the tag named after the color, or a new one (#160). The button at the end of the
//! dots, "Auto-tag Thread", asks the model to choose among the tags (#215), "More Tags…" lists
//! every tag to apply or take off, and "Apply Tag to Subthreads" gives the threads below the
//! thread's tags. "Manage Tags…", in "More Tags…" as in the reference's tag picker (#215) and in
//! the filter menu, opens the manager, which creates, renames, recolors and
//! deletes the tags, and favorites them into `thread_list.favorite_tags` (#160). The row shows a
//! dot for each tag, or their names with "Show Tag Names".

use std::collections::HashMap;

use editor::Editor;
use gpui::{ClickEvent, Entity, Focusable as _};
use trama_core::{Tag, TagColor, TagId, ThreadId};
use ui::prelude::*;

use super::context_menu::{menu_row, modal, panel, settled};
use super::{MenuItem, Sidebar};
use crate::sidebar_data::ThreadRow;
use crate::style::{self, color};

/// What the manager says before deleting a tag, as the reference.
pub const DELETE_TAG_MESSAGE: &str = "Remove this tag from all threads? The threads are kept.";
/// What the tag lists say while the instance has no tags, as the reference.
pub const NO_TAGS: &str = "No tags yet";
/// What the manager says of the favorites, as the reference.
pub const FAVORITES_HINT: &str = "Favorite tags appear in thread context menus.";

/// The tag manager over the window.
pub(super) struct TagManager {
    view: ManagerView,
}

enum ManagerView {
    List,
    /// A new tag (`tag` is `None`) or one being edited.
    Edit(TagEdit),
    /// Asks before deleting the tag.
    Delete(TagId),
}

struct TagEdit {
    tag: Option<TagId>,
    name: Entity<Editor>,
    color: TagColor,
    saving: bool,
    /// Why the last save was refused.
    error: Option<String>,
}

/// What a dot of the thread's menu stands for, as the reference's `QuickTagShortcut`.
#[derive(Debug, Clone, Copy)]
enum QuickTag {
    /// The tag the color keeps, chosen or made on the first click.
    Color(TagColor),
    /// A favorite tag (`thread_list.favorite_tags`).
    Tag(TagId),
}

/// A dot of the thread's menu, with its tooltip and whether the thread has its tag.
struct QuickTagDot {
    target: QuickTag,
    color: TagColor,
    name: String,
    checked: bool,
}

const QUICK_TAG_ROW_WIDTH: f32 = 216.;
const QUICK_TAGS_MAX_HEIGHT: f32 = 112.;

/// A tag's dot.
fn dot(tag: TagColor, size: f32) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .bg(color(style::tag_color(tag)))
}

impl Sidebar {
    /// Applies the tag to the thread, or takes it off.
    pub fn set_thread_tag(
        &mut self,
        thread: ThreadId,
        tag: TagId,
        applied: bool,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.host.runtime().clone();
        self.run(
            async move { runtime.set_thread_tag(thread, tag, applied).await },
            "Could not tag thread",
            cx,
        );
    }

    /// The color shortcut: applies its tag to the thread, or takes it off; the first click chooses
    /// the tag named after the color, or makes one (#160).
    pub fn toggle_color_tag(&mut self, thread: ThreadId, tag: TagColor, cx: &mut Context<Self>) {
        let runtime = self.host.runtime().clone();
        self.run(
            async move { runtime.toggle_color_tag(thread, tag).await },
            "Could not tag thread",
            cx,
        );
    }

    /// The tag a color shortcut applies, once a click chose it, and whether the thread has it.
    fn color_shortcut(&self, thread: ThreadId, tag: TagColor) -> Option<(&Tag, bool)> {
        let found = self.data.tag(*self.data.color_shortcuts.get(&tag)?)?;
        let applied = self
            .data
            .any_thread(thread)
            .is_some_and(|row| row.tags.contains(&found.id));
        Some((found, applied))
    }

    /// Asks the model for the tag that fits the thread and applies it ("Auto-tag Thread", L57);
    /// the item says "Choosing a tag…" meanwhile, and a refusal shows in a notice.
    pub fn auto_tag(&mut self, thread: ThreadId, cx: &mut Context<Self>) {
        if !self.auto_tagging.insert(thread) {
            return;
        }
        let runtime = self.host.runtime().clone();
        cx.notify();
        let done = self
            .host
            .spawn(async move { runtime.auto_tag_thread(thread).await.map(|_| ()) });
        cx.spawn(async move |this, cx| {
            let result = done.await;
            this.update(cx, |this, cx| {
                this.auto_tagging.remove(&thread);
                if let Err(error) = settled(result) {
                    this.notice("Auto-tag Thread", error, cx);
                }
                this.reload(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Gives every thread below the thread its tags ("Apply Tag to Subthreads").
    pub fn apply_tags_to_subthreads(&mut self, thread: ThreadId, cx: &mut Context<Self>) {
        let runtime = self.host.runtime().clone();
        self.run(
            async move {
                runtime.apply_tags_to_subthreads(thread).await?;
                Ok(())
            },
            "Could not tag subthreads",
            cx,
        );
    }

    /// Opens the tag manager ("Manage Tags…"), on its list of tags.
    pub fn open_tag_manager(&mut self, cx: &mut Context<Self>) {
        self.settings.reload_favorite_tags();
        self.thread_menu = None;
        self.header_menu = None;
        self.tag_manager = Some(TagManager {
            view: ManagerView::List,
        });
        cx.notify();
    }

    /// Whether the tag manager is open.
    pub const fn tag_manager_open(&self) -> bool {
        self.tag_manager.is_some()
    }

    /// Why the manager refused the last save of a tag, if it did.
    pub fn tag_manager_error(&self) -> Option<&str> {
        match &self.tag_manager.as_ref()?.view {
            ManagerView::Edit(edit) => edit.error.as_deref(),
            _ => None,
        }
    }

    /// Closes the tag manager.
    pub fn close_tag_manager(&mut self, cx: &mut Context<Self>) {
        self.tag_manager = None;
        cx.notify();
    }

    /// Opens the editor of a new tag, or of the tag, with its name and color.
    pub fn edit_tag(&mut self, tag: Option<TagId>, window: &mut Window, cx: &mut Context<Self>) {
        let known = tag.and_then(|id| self.data.tag(id)).cloned();
        let text = known
            .as_ref()
            .map(|tag| tag.name.clone())
            .unwrap_or_default();
        let name = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text("Tag name", window, cx);
            editor.set_text(text, window, cx);
            editor.select_all(&editor::actions::SelectAll, window, cx);
            editor
        });
        window.focus(&name.read(cx).focus_handle(cx), cx);
        self.tag_manager = Some(TagManager {
            view: ManagerView::Edit(TagEdit {
                tag,
                name,
                color: known.map_or(TagColor::Orange, |tag| tag.color),
                saving: false,
                error: None,
            }),
        });
        cx.notify();
    }

    /// Picks the color of the tag being edited; the name keeps the focus, so ↩ still saves.
    pub fn choose_tag_color(&mut self, tag: TagColor, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(TagManager {
            view: ManagerView::Edit(edit),
        }) = &mut self.tag_manager
        {
            edit.color = tag;
            window.focus(&edit.name.read(cx).focus_handle(cx), cx);
            cx.notify();
        }
    }

    /// Whether the manager is editing a tag.
    pub(super) const fn editing_tag(&self) -> bool {
        matches!(
            self.tag_manager,
            Some(TagManager {
                view: ManagerView::Edit(_)
            })
        )
    }

    /// Saves the tag being edited and goes back to the list; a refused name stays in the
    /// editor, with the reason.
    pub fn save_tag(&mut self, cx: &mut Context<Self>) {
        let Some(TagManager {
            view: ManagerView::Edit(edit),
        }) = &mut self.tag_manager
        else {
            return;
        };
        if edit.saving {
            return;
        }
        edit.saving = true;
        let editor_id = edit.name.entity_id();
        let (tag, color, name) = (edit.tag, edit.color, edit.name.read(cx).text(cx));
        let runtime = self.host.runtime().clone();
        let done = self.host.spawn(async move {
            match tag {
                Some(tag) => runtime.update_tag(tag, name, color).await,
                None => runtime.create_tag(name, color).await,
            }
        });
        cx.spawn(async move |this, cx| {
            let result = settled(done.await);
            this.update(cx, |this, cx| {
                let Some(TagManager {
                    view: ManagerView::Edit(edit),
                }) = &mut this.tag_manager
                else {
                    return;
                };
                if edit.name.entity_id() != editor_id {
                    return;
                }
                match result {
                    Ok(_) => this.back_to_tags(cx),
                    Err(error) => {
                        edit.saving = false;
                        edit.error = Some(error);
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Goes back to the list of tags without saving.
    pub fn back_to_tags(&mut self, cx: &mut Context<Self>) {
        if let Some(manager) = &mut self.tag_manager {
            manager.view = ManagerView::List;
            cx.notify();
        }
    }

    /// Asks before deleting the tag.
    pub fn ask_delete_tag(&mut self, tag: TagId, cx: &mut Context<Self>) {
        if let Some(manager) = &mut self.tag_manager {
            manager.view = ManagerView::Delete(tag);
            cx.notify();
        }
    }

    /// Deletes the tag the manager asked about, and goes back to the list.
    pub fn confirm_delete_tag(&mut self, cx: &mut Context<Self>) {
        let Some(TagManager {
            view: ManagerView::Delete(tag),
        }) = self.tag_manager
        else {
            return;
        };
        self.back_to_tags(cx);
        let runtime = self.host.runtime().clone();
        self.run_reporting(
            async move { runtime.delete_tag(tag).await },
            "Could not delete tag",
            move |this, (), cx| {
                this.settings.remove_favorite_tag(tag);
                cx.notify();
            },
            cx,
        );
    }

    /// The dots of the thread's menu (`quick-tag-row`), each checked when the thread has its tag:
    /// the favorite tags, in their order, or the color shortcuts while there are none. At the end,
    /// the "Auto-tag Thread" button (`auto-tag`), with `auto_tag` as its tooltip (#215).
    pub(super) fn render_quick_tags(
        &self,
        thread: ThreadId,
        auto_tag: Option<&'static str>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let shortcuts = self.quick_tags(thread);
        let choosing = self.auto_tagging.contains(&thread);
        h_flex()
            .id("quick-tag-row")
            .debug_selector(|| "quick-tag-row".to_owned())
            .max_w(px(QUICK_TAG_ROW_WIDTH))
            .max_h(px(QUICK_TAGS_MAX_HEIGHT))
            .flex_wrap()
            .overflow_y_scroll()
            .px_2()
            .py_1()
            .gap_1p5()
            .children(
                shortcuts
                    .into_iter()
                    .enumerate()
                    .map(|(position, shortcut)| {
                        let id = match shortcut.target {
                            QuickTag::Color(tag) => format!("quick-tag-{}", tag.as_str()),
                            QuickTag::Tag(tag) => format!("quick-tag-{tag}"),
                        };
                        let selector = if shortcut.checked {
                            format!("{id}-checked")
                        } else {
                            id.clone()
                        };
                        let target = shortcut.target;
                        let tag_color = shortcut.color;
                        div()
                            .id(SharedString::from(format!("{id}-{position}")))
                            .debug_selector(move || selector)
                            .flex_none()
                            .size(px(16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .cursor_pointer()
                            .when(shortcut.checked, |this| {
                                this.border_1().border_color(color(style::TEXT))
                            })
                            .hover(|this| this.bg(color(style::ROW_HOVER)))
                            .child(
                                dot(tag_color, 10.).debug_selector(move || {
                                    format!("{id}-dot-{}", tag_color.as_str())
                                }),
                            )
                            .tooltip(ui::Tooltip::text(shortcut.name))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                match target {
                                    QuickTag::Color(tag) => {
                                        this.toggle_color_tag(thread, tag, cx);
                                    }
                                    QuickTag::Tag(tag) => {
                                        let runtime = this.host.runtime().clone();
                                        this.run(
                                                async move {
                                                    runtime.toggle_thread_tag(thread, tag).await
                                                },
                                                "Could not tag thread",
                                                cx,
                                            );
                                    }
                                }
                            }))
                    }),
            )
            .when_some(auto_tag, |row, label| {
                row.child(
                    div()
                        .id("auto-tag")
                        .debug_selector(|| MenuItem::AutoTag.selector().to_owned())
                        .flex_none()
                        .size(px(16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .cursor_pointer()
                        .bg(color(style::ROW_HOVER))
                        .child(Icon::new(IconName::Sparkle).size(IconSize::XSmall).color(
                            if choosing {
                                Color::Muted
                            } else {
                                Color::Accent
                            },
                        ))
                        .tooltip(ui::Tooltip::text(label))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            this.choose(thread, MenuItem::AutoTag, window, cx);
                        })),
                )
            })
            .into_any_element()
    }

    /// The dots of the thread's menu, as the reference's `quick_tag_menu_items`: the favorite
    /// tags that still exist, in the settings' order, or the eight color shortcuts when the
    /// setting is unset.
    fn quick_tags(&self, thread: ThreadId) -> Vec<QuickTagDot> {
        match self.settings.list.favorite_tags.as_deref() {
            Some([]) => Vec::new(),
            Some(favorites) => {
                let catalog: HashMap<_, _> =
                    self.data.tags.iter().map(|tag| (tag.id, tag)).collect();
                let row = self.data.any_thread(thread);
                favorites
                    .iter()
                    .filter_map(|id| catalog.get(id))
                    .map(|tag| QuickTagDot {
                        target: QuickTag::Tag(tag.id),
                        color: tag.color,
                        name: tag.name.clone(),
                        checked: row.is_some_and(|row| row.tags.contains(&tag.id)),
                    })
                    .collect()
            }
            None => TagColor::ALL
                .into_iter()
                .map(|tag| {
                    let shortcut = self.color_shortcut(thread, tag);
                    QuickTagDot {
                        target: QuickTag::Color(tag),
                        color: shortcut.map_or(tag, |(known, _)| known.color),
                        name: shortcut.map_or_else(
                            || tag.label().to_owned(),
                            |(known, _)| known.name.clone(),
                        ),
                        checked: shortcut.is_some_and(|(_, on)| on),
                    }
                })
                .collect(),
        }
    }

    /// "More Tags…": every tag, checked when the thread has it.
    pub(super) fn render_tags_submenu(&self, thread: ThreadId, cx: &Context<Self>) -> AnyElement {
        let applied = self
            .data
            .any_thread(thread)
            .map(|row| row.tags.clone())
            .unwrap_or_default();
        panel("thread-menu-tags-submenu")
            .when(self.data.tags.is_empty(), |this| {
                this.child(muted_line("thread-menu-no-tags", NO_TAGS))
            })
            .children(self.data.tags.iter().map(|tag| {
                let (id, on) = (tag.id, applied.contains(&tag.id));
                let selector = format!("thread-tag-option-{id}");
                let shown = if on {
                    format!("{selector}-checked")
                } else {
                    selector.clone()
                };
                h_flex()
                    .id(SharedString::from(selector))
                    .debug_selector(move || shown)
                    .px_2()
                    .py_0p5()
                    .gap_2()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|row| row.bg(color(style::ROW_HOVER)))
                    .child(dot(tag.color, 8.))
                    .child(
                        div()
                            .flex_1()
                            .child(Label::new(tag.name.clone()).size(LabelSize::Small)),
                    )
                    .when(on, |row| {
                        row.child(
                            Icon::new(IconName::Check)
                                .size(IconSize::XSmall)
                                .color(Color::Accent),
                        )
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.set_thread_tag(thread, id, !on, cx);
                    }))
            }))
            .child(div().my_1().h(px(1.)).bg(color(style::BORDER_VARIANT)))
            .child(
                menu_row(MenuItem::ManageTags.selector(), "Manage Tags…", None).on_click(
                    cx.listener(move |this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.choose(thread, MenuItem::ManageTags, window, cx);
                    }),
                ),
            )
            .into_any_element()
    }

    /// The thread's tags in its row: a dot for each, with their names on hover, or their names
    /// under the title with "Show Tag Names".
    pub(super) fn render_row_tags(&self, thread: &ThreadRow) -> Option<AnyElement> {
        let tags: Vec<_> = thread
            .tags
            .iter()
            .filter_map(|id| self.data.tag(*id))
            .collect();
        if tags.is_empty() || self.settings.list.show_tag_names {
            return None;
        }
        let id = thread.id;
        let names = tags
            .iter()
            .map(|tag| tag.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        Some(
            h_flex()
                .id(SharedString::from(format!("thread-tags-{id}")))
                .debug_selector(move || format!("thread-tags-{id}"))
                .flex_none()
                .gap_0p5()
                .children(tags.iter().map(|tag| {
                    let selector = format!("thread-tag-{id}-{}", tag.id);
                    dot(tag.color, 6.).debug_selector(move || selector)
                }))
                .tooltip(ui::Tooltip::text(names))
                .into_any_element(),
        )
    }

    /// The names of the thread's tags under its title, with "Show Tag Names".
    pub(super) fn render_tag_names(&self, thread: &ThreadRow) -> Option<AnyElement> {
        if !self.settings.list.show_tag_names {
            return None;
        }
        let id = thread.id;
        let tags: Vec<_> = thread
            .tags
            .iter()
            .filter_map(|tag| self.data.tag(*tag))
            .collect();
        (!tags.is_empty()).then(|| {
            h_flex()
                .gap_1p5()
                .children(tags.into_iter().map(|tag| {
                    let selector = format!("thread-tag-name-{id}-{}", tag.id);
                    h_flex()
                        .debug_selector(move || selector)
                        .gap_0p5()
                        .child(dot(tag.color, 6.))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(color(style::tag_color(tag.color)))
                                .child(tag.name.clone()),
                        )
                }))
                .into_any_element()
        })
    }

    /// The tag manager: the list of tags, the editor of one or the question before deleting one.
    pub(super) fn render_tag_manager(
        &self,
        manager: &TagManager,
        cx: &Context<Self>,
    ) -> AnyElement {
        match &manager.view {
            ManagerView::List => self.render_tag_list(cx),
            ManagerView::Edit(edit) => render_tag_editor(edit, cx),
            ManagerView::Delete(_) => render_tag_delete(cx),
        }
    }

    fn render_tag_list(&self, cx: &Context<Self>) -> AnyElement {
        modal("tag-manager", 360.)
            .child(
                h_flex()
                    .justify_between()
                    .child(Label::new("Manage Tags"))
                    .child(
                        div()
                            .debug_selector(|| "back-from-tag-manager".to_owned())
                            .child(
                                IconButton::new("back-from-tag-manager", IconName::Close)
                                    .icon_size(IconSize::Small)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.close_tag_manager(cx)),
                                    ),
                            ),
                    ),
            )
            .child(muted_line("tag-manager-favorites-hint", FAVORITES_HINT))
            .when(self.data.tags.is_empty(), |this| {
                this.child(muted_line("tag-manager-empty", NO_TAGS))
            })
            .children(self.data.tags.iter().map(|tag| {
                let id = tag.id;
                let favorite = match &self.settings.list.favorite_tags {
                    Some(favorites) => favorites.contains(&id),
                    None => self
                        .data
                        .color_shortcuts
                        .values()
                        .any(|mapped| *mapped == id),
                };
                h_flex()
                    .debug_selector(move || format!("tag-row-{id}"))
                    .gap_2()
                    .child(dot(tag.color, 8.))
                    .child(
                        div().flex_1().min_w_0().child(
                            Label::new(tag.name.clone())
                                .size(LabelSize::Small)
                                .truncate(),
                        ),
                    )
                    .child(favorite_button(id, favorite, cx))
                    .child(
                        div()
                            .debug_selector(move || format!("edit-tag-{id}"))
                            .child(
                                IconButton::new(
                                    SharedString::from(format!("edit-tag-{id}")),
                                    IconName::Pencil,
                                )
                                .icon_size(IconSize::Small)
                                .icon_color(Color::Muted)
                                .tooltip(ui::Tooltip::text("Edit Tag"))
                                .on_click(cx.listener(
                                    move |this, _: &ClickEvent, window, cx| {
                                        this.edit_tag(Some(id), window, cx);
                                    },
                                )),
                            ),
                    )
                    .child(
                        div()
                            .debug_selector(move || format!("delete-tag-{id}"))
                            .child(
                                IconButton::new(
                                    SharedString::from(format!("delete-tag-{id}")),
                                    IconName::Trash,
                                )
                                .icon_size(IconSize::Small)
                                .icon_color(Color::Muted)
                                .tooltip(ui::Tooltip::text("Delete Tag"))
                                .on_click(cx.listener(
                                    move |this, _: &ClickEvent, _, cx| {
                                        this.ask_delete_tag(id, cx);
                                    },
                                )),
                            ),
                    )
            }))
            .child(
                h_flex().mt_1().justify_end().child(
                    div().debug_selector(|| "create-tag".to_owned()).child(
                        Button::new("create-tag", "New Tag")
                            .style(ButtonStyle::Filled)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.edit_tag(None, window, cx);
                            })),
                    ),
                ),
            )
            .into_any_element()
    }
}

fn render_tag_editor(edit: &TagEdit, cx: &Context<Sidebar>) -> AnyElement {
    let title = if edit.tag.is_some() {
        "Edit Tag"
    } else {
        "New Tag"
    };
    modal("tag-editor", 360.)
        .child(Label::new(title))
        .child(
            div()
                .debug_selector(|| "tag-settings-name".to_owned())
                .key_context("TagName")
                .px_2()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(color(style::BORDER_VARIANT))
                .child(edit.name.clone()),
        )
        .child(h_flex().gap_1p5().children(TagColor::ALL.map(|tag| {
            let checked = edit.color == tag;
            let id = format!("tag-editor-color-{}", tag.as_str());
            let selector = if checked {
                format!("{id}-checked")
            } else {
                id.clone()
            };
            div()
                .id(SharedString::from(id))
                .debug_selector(move || selector)
                .size(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .when(checked, |this| {
                    this.border_1().border_color(color(style::TEXT))
                })
                .child(dot(tag, 12.))
                .tooltip(ui::Tooltip::text(tag.label()))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.choose_tag_color(tag, window, cx);
                }))
        })))
        .when_some(edit.error.clone(), |this, error| {
            this.child(
                div()
                    .debug_selector(|| "tag-settings-error".to_owned())
                    .child(Label::new(error).size(LabelSize::Small).color(Color::Error)),
            )
        })
        .child(
            h_flex()
                .mt_1()
                .gap_2()
                .justify_end()
                .child(
                    div()
                        .debug_selector(|| "cancel-tag-settings".to_owned())
                        .child(
                            Button::new("cancel-tag-settings", "Cancel")
                                .style(ButtonStyle::Subtle)
                                .on_click(cx.listener(|this, _, _, cx| this.back_to_tags(cx))),
                        ),
                )
                .child(
                    div()
                        .debug_selector(|| "save-tag-settings".to_owned())
                        .child(
                            Button::new("save-tag-settings", "Save")
                                .style(ButtonStyle::Filled)
                                .on_click(cx.listener(|this, _, _, cx| this.save_tag(cx))),
                        ),
                ),
        )
        .into_any_element()
}

fn render_tag_delete(cx: &Context<Sidebar>) -> AnyElement {
    modal("tag-delete-confirmation", 360.)
        .child(Label::new("Delete Tag"))
        .child(
            Label::new(DELETE_TAG_MESSAGE)
                .size(LabelSize::Small)
                .color(Color::Muted),
        )
        .child(
            h_flex()
                .mt_1()
                .gap_2()
                .justify_end()
                .child(
                    div()
                        .debug_selector(|| "cancel-delete-tag".to_owned())
                        .child(
                            Button::new("cancel-delete-tag", "Cancel")
                                .style(ButtonStyle::Subtle)
                                .on_click(cx.listener(|this, _, _, cx| this.back_to_tags(cx))),
                        ),
                )
                .child(
                    div()
                        .debug_selector(|| "confirm-delete-tag".to_owned())
                        .child(
                            Button::new("confirm-delete-tag", "Delete")
                                .style(ButtonStyle::Tinted(ui::TintColor::Error))
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.confirm_delete_tag(cx)),
                                ),
                        ),
                ),
        )
        .into_any_element()
}

/// The star of a tag in the manager (`favorite-tag-<id>`), filled on a favorite, which favorites
/// the tag or takes it back.
fn favorite_button(tag: TagId, favorite: bool, cx: &Context<Sidebar>) -> impl IntoElement {
    let id = format!("favorite-tag-{tag}");
    let selector = if favorite {
        format!("{id}-checked")
    } else {
        id.clone()
    };
    div().debug_selector(move || selector).child(
        IconButton::new(
            SharedString::from(id),
            if favorite {
                IconName::StarFilled
            } else {
                IconName::Star
            },
        )
        .icon_size(IconSize::Small)
        .icon_color(if favorite {
            Color::Accent
        } else {
            Color::Muted
        })
        .tooltip(ui::Tooltip::text(if favorite {
            "Remove from Favorites"
        } else {
            "Add to Favorites"
        }))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.settings.toggle_favorite_tag(tag);
            cx.notify();
        })),
    )
}

fn muted_line(id: &'static str, text: &'static str) -> impl IntoElement {
    div()
        .debug_selector(move || id.to_owned())
        .px_2()
        .py_0p5()
        .child(
            Label::new(text)
                .size(LabelSize::Small)
                .color(Color::Disabled),
        )
}

/// The "Manage Tags…" entry of a menu, with the id.
pub(super) fn manage_tags_entry(id: &'static str, cx: &Context<Sidebar>) -> impl IntoElement {
    menu_row(id, "Manage Tags…", None).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
        cx.stop_propagation();
        this.open_tag_manager(cx);
    }))
}
