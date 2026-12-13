//! Avatars beside text rows. Even a zero-height Zed block suppresses the editor's native cursors
//! on its row, so standalone avatars are prepainted over the gutter after the editor lays out.

use std::sync::Arc;

use editor::{Anchor, RowExt as _, display_map::ToDisplayPoint as _};
use gpui::{ContentMask, WeakEntity, canvas, point, size};
use ui::prelude::*;

use super::block_render::avatar_circle;
use super::{AVATAR_GAP, AVATAR_SIZE, ThreadView, composer_bar::provider_icon};

#[derive(Clone, Copy)]
pub(super) enum AvatarKind {
    Composer,
    Person,
    Agent,
}

impl AvatarKind {
    pub(super) fn element(
        self,
        gutter: Pixels,
        line_height: Pixels,
        view: &ThreadView,
        cx: &App,
    ) -> Div {
        let avatar = match self {
            Self::Composer => avatar_circle("composer-avatar"),
            Self::Person => avatar_circle("user-avatar"),
            Self::Agent => {
                let model = view.store().read(cx).next_model();
                let icon = provider_icon(model.as_ref().map(|model| model.provider.as_str()));
                div()
                    .debug_selector(|| "agent-avatar".to_owned())
                    .absolute()
                    .size(AVATAR_SIZE)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(icon).size(IconSize::Small).color(Color::Muted))
            }
        };
        avatar
            .left((gutter - AVATAR_SIZE - AVATAR_GAP).max(px(0.)))
            .top((line_height - AVATAR_SIZE) / 2.)
    }
}

// Replaced rows still draw their avatar inside the block that owns the row.
pub(super) fn render_avatar_in_block(
    kind: AvatarKind,
    view: &WeakEntity<ThreadView>,
    cx: &mut editor::display_map::BlockContext,
) -> AnyElement {
    let avatar = view.upgrade().map(|view| {
        kind.element(
            cx.margins.gutter.full_width(),
            cx.line_height,
            view.read(cx.app),
            cx.app,
        )
    });
    div().relative().children(avatar).into_any_element()
}

pub(super) struct GutterAvatar {
    pub(super) anchor: Anchor,
    pub(super) kind: AvatarKind,
}

impl ThreadView {
    pub(super) fn render_gutter_avatars(&self, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        let editor = self.editor.clone();
        let avatars = Arc::clone(&self.gutter_avatars);
        canvas(
            move |bounds, window, cx| {
                let Some(view) = view.upgrade() else {
                    return Vec::new();
                };
                let (snapshot, text) = editor.update(cx, |editor, cx| {
                    (editor.snapshot(window, cx), editor.style(cx).clone())
                });
                let rem = window.rem_size();
                let line = text.text.line_height_in_pixels(rem);
                let font = window.text_system().resolve_font(&text.text.font());
                let gutter = snapshot.gutter_dimensions(
                    font,
                    text.text.font_size.to_pixels(rem),
                    &text,
                    window,
                    cx,
                );
                let line_px = f64::from(line);
                let scroll_row =
                    window.pixel_snap_f64(snapshot.scroll_position().y * line_px) / line_px;
                let row_y = |avatar: &GutterAvatar| {
                    (avatar.anchor.to_display_point(&snapshot).row().as_f64() - scroll_row)
                        * line_px
                };
                let first = avatars.partition_point(|avatar| row_y(avatar) <= -line_px);
                let space = size(gutter.full_width().into(), line.into());
                let mut elements = Vec::new();
                for avatar in &avatars[first..] {
                    let y = Pixels::from(row_y(avatar));
                    if y >= bounds.size.height {
                        break;
                    }
                    let avatar = avatar
                        .kind
                        .element(gutter.full_width(), line, view.read(cx), cx);
                    let mut element = div().relative().child(avatar).into_any_element();
                    element.prepaint_as_root(bounds.origin + point(px(0.), y), space, window, cx);
                    elements.push(element);
                }
                elements
            },
            |bounds, elements, window, cx| {
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    for mut element in elements {
                        element.paint(window, cx);
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}
