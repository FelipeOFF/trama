//! The header pinned over the top of the list while it scrolls (B7 of #164), as the reference's
//! `ThreadList::sticky_header` and `ThreadListStickyHeader`: the header of the rows at the top,
//! pushed up by the next one as it arrives. It is a copy of the header, with its clicks and
//! menus. "Projects" is not pinned; the row of each project is, over its threads.

use std::rc::Rc;

use gpui::{
    AvailableSpace, Bounds, ContentMask, Element, ElementId, Entity, GlobalElementId,
    InspectorElementId, LayoutId, ScrollHandle, Style, point, relative, size,
};
use ui::prelude::*;

use super::row_status::ActiveDescendants;
use super::section_header::row_span;
use super::{ROW_HEIGHT, Row, Sidebar};
use crate::style::{self, color};
use crate::thread_list::SectionKind;

/// How far above the top a header has to be to count as scrolled off.
const TOLERANCE: f32 = 0.5;

/// Where a header is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HeaderSurface {
    /// In its place in the list.
    List,
    /// In its place, under its pinned copy, which has its controls and menus.
    Covered,
    /// The copy pinned over the top of the list.
    Pinned,
}

impl HeaderSurface {
    /// The debug selector of the header, which its pinned copy has a name of its own for.
    pub(super) fn selector(self, name: &str) -> String {
        match self {
            Self::Pinned => format!("sticky-{name}"),
            Self::List | Self::Covered => name.to_owned(),
        }
    }
}

/// The header to pin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Pinned {
    pub row: usize,
    /// How far the next header pushed it above the top: zero or less.
    pub push: Pixels,
}

const fn is_header(row: &Row) -> bool {
    matches!(row, Row::Section { .. } | Row::Project { .. })
}

/// The header of the rows at the top of the list, if it is scrolled off, given the span of each
/// row from the top of the list.
pub(super) fn pinned_header(
    rows: &[Row],
    span: impl Fn(usize) -> Option<(Pixels, Pixels)>,
) -> Option<Pinned> {
    let headers = || {
        rows.iter()
            .enumerate()
            .filter(|(_, row)| is_header(row))
            .map(|(index, _)| index)
    };
    let row = headers()
        .take_while(|header| span(*header).is_some_and(|(top, _)| top < px(-TOLERANCE)))
        .last()?;
    if matches!(
        rows[row],
        Row::Section {
            kind: SectionKind::Projects,
            ..
        }
    ) {
        return None;
    }
    let push = headers()
        .find(|header| *header > row)
        .and_then(&span)
        .map_or(Pixels::ZERO, |(top, _)| {
            (top - px(ROW_HEIGHT)).min(Pixels::ZERO)
        });
    Some(Pinned { row, push })
}

/// Draws the pinned header over the list, once the list has laid its rows out.
pub(super) struct StickyHeader {
    pub sidebar: Entity<Sidebar>,
    pub rows: Rc<[Row]>,
    pub scroll: ScrollHandle,
    pub activity: Rc<ActiveDescendants>,
}

impl Element for StickyHeader {
    type RequestLayoutState = ();
    type PrepaintState = Option<AnyElement>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style {
            position: gpui::Position::Absolute,
            ..Style::default()
        };
        style.inset.top = Pixels::ZERO.into();
        style.inset.left = Pixels::ZERO.into();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let window_height = window.viewport_size().height;
        let pinned = pinned_header(&self.rows, |row| row_span(&self.scroll, row))?;
        let row = self.rows[pinned.row].clone();
        let mut header = self.sidebar.update(cx, |sidebar, cx| {
            sidebar.render_pinned(row, pinned.push, window_height, &self.activity, cx)
        });
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let space = size(
                AvailableSpace::Definite(bounds.size.width),
                AvailableSpace::MinContent,
            );
            header.layout_as_root(space, window, cx);
            let origin = point(bounds.origin.x, bounds.origin.y + pinned.push);
            header.prepaint_at(origin, window, cx);
        });
        Some(header)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        header: &mut Option<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(header) = header {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                header.paint(window, cx);
            });
        }
    }
}

impl Sidebar {
    /// The copy of the header pinned over the list.
    fn render_pinned(
        &self,
        row: Row,
        push: Pixels,
        window_height: Pixels,
        activity: &ActiveDescendants,
        cx: &Context<Self>,
    ) -> AnyElement {
        let header = self.render_row(
            row,
            (HeaderSurface::Pinned, true),
            window_height,
            activity,
            cx,
        );
        div()
            .id("sticky-section-header")
            .debug_selector(|| "sticky-section-header".to_owned())
            .w_full()
            .block_mouse_except_scroll()
            .bg(color(style::SIDEBAR_BACKGROUND))
            .border_b_1()
            .border_color(color(style::BORDER_VARIANT))
            .when(push == Pixels::ZERO, Styled::shadow_sm)
            .child(header)
            .into_any_element()
    }
}
