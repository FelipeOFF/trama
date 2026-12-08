//! The menu of the model selector (#151), with its search (#160): the models of the providers
//! and of the external agents under the header of their source, filtered by what the person
//! types, as the reference's `ModelPicker` ("Select a model or agent", "No matching models").

use gpui::{AnyElement, Entity, WeakEntity};
use trama_runtime::{CLAUDE_AGENT, KNOWN_AGENTS, ModelCatalog, ModelSpec};
use ui::prelude::*;

use crate::search_menu::{SearchMenu, SearchMenuDelegate, search_rank};
use crate::thread_store::ThreadStore;

/// The reference's texts of the model selector.
pub const SELECT_MODEL: &str = "Select Model";
pub const SELECT_MODEL_OR_AGENT: &str = "Select a model or agent";
pub const NO_MODELS: &str = "No models available.";
pub const NO_MATCHING_MODELS: &str = "No matching models";
pub const MODELS_LOADING: &str = "Models are still loading. Try again in a moment.";

enum Row {
    Note(&'static str, &'static str),
    Source { id: String, title: String },
    Failure { id: String, text: String },
    Model { spec: ModelSpec, name: String },
}

/// The rows of the model selector that match the search.
pub struct ModelMenuDelegate {
    store: WeakEntity<ThreadStore>,
    rows: Vec<Row>,
    current: Option<ModelSpec>,
    /// The catalog read the rows list.
    loads: u64,
}

impl ModelMenuDelegate {
    fn rows(catalog: &ModelCatalog, query: &str) -> Vec<Row> {
        if catalog
            .sources
            .iter()
            .all(|source| source.models.is_empty())
            && query.is_empty()
        {
            let mut rows = vec![Row::Note("model-catalog-empty", NO_MODELS)];
            rows.extend(
                catalog
                    .sources
                    .iter()
                    .flat_map(|source| Self::source_rows(source, &[])),
            );
            return rows;
        }
        let rows: Vec<Row> = catalog
            .sources
            .iter()
            .flat_map(|source| {
                let mut matches: Vec<_> = source
                    .models
                    .iter()
                    .filter_map(|model| {
                        search_rank(query, &model.name)
                            .into_iter()
                            .chain(search_rank(query, &model.spec.to_string()))
                            .min()
                            .map(|rank| (rank, model))
                    })
                    .collect();
                if matches.is_empty() && !query.is_empty() {
                    return Vec::new();
                }
                matches.sort_by_key(|(rank, _)| *rank);
                let models: Vec<_> = matches.into_iter().map(|(_, model)| model).collect();
                Self::source_rows(source, &models)
            })
            .collect();
        if rows.is_empty() {
            return vec![Row::Note("model-no-matches", NO_MATCHING_MODELS)];
        }
        rows
    }

    fn source_rows(
        source: &trama_runtime::CatalogSource,
        models: &[&trama_runtime::CatalogModel],
    ) -> Vec<Row> {
        let mut rows = vec![Row::Source {
            id: source.id.clone(),
            title: source_title(&source.id, source.agent),
        }];
        if let Some(failure) = &source.failure {
            rows.push(Row::Failure {
                id: source.id.clone(),
                text: failure.clone(),
            });
        }
        rows.extend(models.iter().map(|model| Row::Model {
            spec: model.spec.clone(),
            name: model.name.clone(),
        }));
        rows
    }
}

impl SearchMenuDelegate for ModelMenuDelegate {
    fn placeholder(&self) -> &'static str {
        SELECT_MODEL_OR_AGENT
    }

    fn update(&mut self, query: &str, cx: &App) {
        let Some(store) = self.store.upgrade() else {
            self.rows = Vec::new();
            return;
        };
        let store = store.read(cx);
        self.current = store.next_model().cloned();
        self.loads = store.catalog_loads();
        self.rows = store.catalog().map_or_else(
            || vec![Row::Note("model-catalog-loading", MODELS_LOADING)],
            |catalog| Self::rows(catalog, query),
        );
    }

    fn row_count(&self) -> usize {
        self.rows.len()
    }

    fn selectable(&self, row: usize) -> bool {
        matches!(self.rows.get(row), Some(Row::Model { .. }))
    }

    fn preferred(&self) -> Option<usize> {
        self.rows.iter().position(
            |row| matches!(row, Row::Model { spec, .. } if Some(spec) == self.current.as_ref()),
        )
    }

    fn render_row(&self, row: usize, _: bool) -> AnyElement {
        match &self.rows[row] {
            Row::Note(selector, text) => menu_note(selector, text),
            Row::Source { id, title } => {
                let selector = format!("model-source-{id}");
                div()
                    .debug_selector(move || selector)
                    .px_2()
                    .pt_1p5()
                    .pb_0p5()
                    .child(
                        Label::new(title.clone())
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    )
                    .into_any_element()
            }
            Row::Failure { id, text } => {
                let selector = format!("model-source-failure-{id}");
                div()
                    .debug_selector(move || selector)
                    .px_2()
                    .max_w(px(280.))
                    .child(
                        Label::new(text.clone())
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    )
                    .into_any_element()
            }
            Row::Model { spec, name } => model_row(
                format!("model-{spec}"),
                name.clone(),
                self.current.as_ref() == Some(spec),
            ),
        }
    }

    fn confirm(&mut self, row: usize, _: &mut Window, cx: &mut App) {
        if let Some(Row::Model { spec, .. }) = self.rows.get(row) {
            let spec = spec.clone();
            self.store
                .update(cx, |store, cx| store.choose_model(spec, cx))
                .ok();
        }
    }
}

/// The menu of the model selector, which asks for the catalog as it opens and lists it again when
/// it arrives.
pub(super) fn build_model_menu(
    store: &WeakEntity<ThreadStore>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SearchMenu<ModelMenuDelegate>> {
    store.update(cx, ThreadStore::open_catalog).ok();
    let delegate = ModelMenuDelegate {
        store: store.clone(),
        rows: Vec::new(),
        current: None,
        loads: 0,
    };
    let menu = cx.new(|cx| SearchMenu::new(delegate, window, cx));
    if let Some(store) = store.upgrade() {
        menu.update(cx, |menu, cx| {
            let read = cx.observe(
                &store,
                |menu: &mut SearchMenu<ModelMenuDelegate>, store, cx| {
                    if store.read(cx).catalog_loads() != menu.delegate().loads {
                        menu.refresh(cx);
                    }
                },
            );
            menu.keep(read);
        });
    }
    menu
}

/// The header of a source: the provider's id, or the agent's name as the reference groups it,
/// as "Codex (ACP)".
fn source_title(id: &str, agent: bool) -> String {
    match (id, agent) {
        (CLAUDE_AGENT, _) => "Claude Agent (ACP)".to_owned(),
        (id, true) => {
            let known = KNOWN_AGENTS.iter().find(|known| known.id == id);
            format!("{} (ACP)", known.map_or(id, |known| known.policy.name))
        }
        (id, false) => id.to_owned(),
    }
}

fn model_row(selector: String, name: String, selected: bool) -> AnyElement {
    h_flex()
        .debug_selector(move || selector)
        .px_2()
        .py_1()
        .gap_1p5()
        .child(div().w(px(14.)).when(selected, |this| {
            this.child(Icon::new(IconName::Check).size(IconSize::XSmall))
        }))
        .child(Label::new(name).size(LabelSize::Small))
        .into_any_element()
}

fn menu_note(selector: &'static str, text: &'static str) -> AnyElement {
    div()
        .debug_selector(move || selector.to_owned())
        .px_2()
        .py_1()
        .child(Label::new(text).size(LabelSize::Small).color(Color::Muted))
        .into_any_element()
}
