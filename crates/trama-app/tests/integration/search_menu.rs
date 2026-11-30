//! The menu with a search field and rows (the "Add Project to Thread" and model menus): reading
//! its rows again keeps the row the person moved to with the arrows, and typing selects the first.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{AnyElement, App, IntoElement as _, TestAppContext, Window, div};
use trama_app::search_menu::{SearchMenu, SearchMenuDelegate};

struct Rows(Vec<&'static str>);

impl SearchMenuDelegate for Rows {
    fn placeholder(&self) -> &'static str {
        "Search…"
    }

    fn update(&mut self, _: &str, _: &App) {
        if self.0.is_empty() {
            self.0 = vec!["a", "b", "c"];
        } else {
            self.0 = vec!["new", "a", "b", "c"];
        }
    }

    fn row_count(&self) -> usize {
        self.0.len()
    }

    fn selectable(&self, _: usize) -> bool {
        true
    }

    fn row_key(&self, row: usize) -> std::ffi::OsString {
        self.0[row].into()
    }

    fn render_row(&self, _: usize, _: bool) -> AnyElement {
        div().into_any_element()
    }

    fn confirm(&mut self, _: usize, _: &mut Window, _: &mut App) {}
}

#[gpui::test]
fn reading_the_rows_again_keeps_the_row_the_arrows_selected(cx: &mut TestAppContext) {
    cx.update(|cx| trama_app::init(cx).unwrap());
    let (menu, cx) = cx.add_window_view(|window, cx| SearchMenu::new(Rows(vec![]), window, cx));

    menu.update(cx, |menu, cx| {
        menu.select_next(true, cx);
        menu.select_next(true, cx);
    });
    menu.update(cx, SearchMenu::reload);

    assert_eq!(menu.read_with(cx, |menu, _| menu.selected()), Some(3));

    menu.update(cx, SearchMenu::refresh);

    assert_eq!(menu.read_with(cx, |menu, _| menu.selected()), Some(0));
}
