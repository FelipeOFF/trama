//! The model picker of the composer's footer (#183), as the reference's `ModelPicker`: two panes,
//! the sources on the left and the models of the chosen source on the right, each with its own
//! search.
//!
//! - The sources: "Favorites", then the providers of the Trama agent, the subscriptions before
//!   the keys (L183), then "Other Agents", the external agents.
//! - The models: the source's favorites, with their star, then all its models, with the check on
//!   the one of the next turn. "Favorites" lists every favorite.
//! - ⇥ and ⇧⇥ move between the two searches (`ToggleModelPickerPane`), and ⌘B collapses the
//!   sources pane and remembers it (`ToggleModelPickerSources`). Collapsed, the models pane lists
//!   every source's models under its name, as the picker did before (#151, #160).
//! - The star keeps the model in `model_picker.favorites`, which ⌥⇥ cycles from the composer.
//! - "Default (<model>)" heads the models of the native source the default model is of (L187):
//!   it puts the thread on the default model, the `model` setting or the H17 order, and names the
//!   model the default resolves to now. An external agent's own `default` choice, when it announces
//!   one, heads its models the same way, with the model the agent says it runs on.

use std::path::PathBuf;

use editor::{Editor, EditorEvent};
use gpui::{
    AnyElement, App, ClickEvent, Context, DismissEvent, Entity, EventEmitter, FocusHandle,
    Focusable, ScrollHandle, Subscription, Task, WeakEntity, Window,
};
use trama_runtime::{CatalogSource, ModelCatalog, ModelSpec};
use ui::prelude::*;

use super::composer_bar::provider_icon;
use crate::model_picker_settings::{self, ModelPickerSettings};
use crate::search_menu::search_rank;
use crate::style::{self, color};
use crate::thread_store::ThreadStore;
use crate::{ToggleModelPickerPane, ToggleModelPickerSources};

/// The reference's texts of the model picker.
pub const SELECT_MODEL: &str = "Select Model";
pub const SELECT_A_SOURCE: &str = "Select a source...";
pub const SELECT_A_MODEL: &str = "Select a model...";
pub const FAVORITES: &str = "Favorites";
pub const MODELS: &str = "Models";
/// The row of the default model (L187).
pub const DEFAULT: &str = "Default";
/// The value of an external agent's own default choice of model.
const AGENT_DEFAULT: &str = "default";
pub const OTHER_AGENTS: &str = "Other Agents";
/// The group of the native agent's sources, which the reference names after itself ("Delta
/// Agent").
pub const TRAMA_AGENT: &str = "Trama Agent";
pub const NO_MODELS: &str = "No models available.";
pub const NO_MATCHING_MODELS: &str = "No matching models";
pub const NO_FAVORITES: &str = "No favorite models available. Star a model to add it here.";
pub const MODELS_LOADING: &str = "Models are still loading. Try again in a moment.";
/// A source whose models are on their way (#237), as the reference's `render_catalog_status`.
pub const LOADING_MODELS: &str = "Loading models…";
/// The reference's failure of a source's models, with the reason after it, and its button.
pub const FAILED_TO_LOAD_MODELS: &str = "Failed to load models:";
pub const RETRY: &str = "Retry";

/// The key context of the picker.
pub const MODEL_PICKER_CONTEXT: &str = "ModelPicker";

/// The width of each pane, as print 36.
const PANE_WIDTH: f32 = 232.;
const PANE_HEIGHT: f32 = 360.;

/// A source of the left pane: "Favorites" or a source of the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceKey {
    Favorites,
    Source(String),
}

impl SourceKey {
    fn selector(&self) -> String {
        match self {
            Self::Favorites => "model-source-favorites".to_owned(),
            Self::Source(id) => format!("model-source-{id}"),
        }
    }
}

enum SourceRow {
    Group(&'static str, &'static str),
    Source {
        key: SourceKey,
        name: String,
        icon: IconName,
    },
}

enum ModelRow {
    Header(String, String),
    Note(String, String),
    /// Why the source's models could not be listed, with "Retry" (#214), as the reference's
    /// `render_catalog_status`.
    Failure {
        source: String,
        reason: String,
    },
    /// A source whose models are still on their way (#237).
    Loading(String),
    Model {
        spec: ModelSpec,
        name: String,
        /// What the agent says of the choice, shown muted in parentheses, as the model its
        /// `default` choice runs on.
        detail: Option<String>,
        /// Whether it lists under "Favorites", with its own selector.
        favorite_section: bool,
    },
    /// "Default (<model>)" of the native agent (L187), with the model the default resolves to.
    Default {
        spec: ModelSpec,
        name: String,
    },
}

impl ModelRow {
    /// Whether choosing the row chooses the model of the next turn.
    const fn choosable(&self) -> bool {
        matches!(self, Self::Model { .. } | Self::Default { .. })
    }
}

/// Which pane has the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Sources,
    Models,
}

/// The picker.
pub struct ModelPicker {
    store: WeakEntity<ThreadStore>,
    settings_file: PathBuf,
    settings: ModelPickerSettings,
    sources_editor: Entity<Editor>,
    models_editor: Entity<Editor>,
    pane: Pane,
    source: Option<SourceKey>,
    source_rows: Vec<SourceRow>,
    source_selected: Option<usize>,
    model_rows: Vec<ModelRow>,
    model_selected: Option<usize>,
    current: Option<ModelSpec>,
    /// Whether the next turn runs on the default model, and the model the default resolves to,
    /// with its name.
    on_default: bool,
    default: Option<(ModelSpec, String)>,
    /// The catalog read the rows list.
    loads: u64,
    sources_scroll: ScrollHandle,
    models_scroll: ScrollHandle,
    probe: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl std::fmt::Debug for ModelPicker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModelPicker")
            .field("pane", &self.pane)
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

impl EventEmitter<DismissEvent> for ModelPicker {}

impl Focusable for ModelPicker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.pane {
            Pane::Sources => self.sources_editor.focus_handle(cx),
            Pane::Models => self.models_editor.focus_handle(cx),
        }
    }
}

impl ModelPicker {
    /// The picker, which asks for the catalog as it opens and lists it again when it arrives, with
    /// the focus in the models' search.
    pub fn build(
        store: &WeakEntity<ThreadStore>,
        settings_file: PathBuf,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let store = store.clone();
        cx.new(|cx| Self::new(store, settings_file, window, cx))
    }

    fn new(
        store: WeakEntity<ThreadStore>,
        settings_file: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = |placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut editor = Editor::single_line(window, cx);
                editor.set_placeholder_text(placeholder, window, cx);
                editor
            })
        };
        let sources_editor = editor(SELECT_A_SOURCE, window, cx);
        let models_editor = editor(SELECT_A_MODEL, window, cx);
        window.focus(&models_editor.focus_handle(cx), cx);
        let mut subscriptions = vec![
            cx.subscribe(&sources_editor, |this, _, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::BufferEdited) {
                    this.list_sources(cx);
                    this.select_first_source(cx);
                    cx.notify();
                }
            }),
            cx.subscribe(&models_editor, |this, _, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::BufferEdited) {
                    this.list_models(cx);
                    this.select_first_model();
                    cx.notify();
                }
            }),
            cx.subscribe(&cx.entity(), |this, _, _: &DismissEvent, _| {
                this.probe = None;
            }),
        ];
        if let Some(store) = store.upgrade() {
            subscriptions.push(cx.observe(&store, |this: &mut Self, store, cx| {
                let store = store.read(cx);
                let default = store.default_model();
                if store.catalog_revision() != this.loads
                    || store.uses_default_model() != this.on_default
                    || default != this.default.as_ref().map(|(spec, _)| spec)
                {
                    this.reload(cx);
                }
            }));
        }
        let probe = store.update(cx, ThreadStore::open_catalog).ok();
        let settings = ModelPickerSettings::load(&settings_file);
        let mut this = Self {
            store,
            settings_file,
            settings,
            sources_editor,
            models_editor,
            pane: Pane::Models,
            source: None,
            source_rows: Vec::new(),
            source_selected: None,
            model_rows: Vec::new(),
            model_selected: None,
            current: None,
            on_default: false,
            default: None,
            loads: 0,
            sources_scroll: ScrollHandle::new(),
            models_scroll: ScrollHandle::new(),
            probe,
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        this
    }

    /// The pane with the focus.
    pub const fn pane(&self) -> Pane {
        self.pane
    }

    /// The source whose models the right pane lists.
    pub const fn source(&self) -> Option<&SourceKey> {
        self.source.as_ref()
    }

    /// Whether the sources pane is collapsed.
    pub const fn sources_collapsed(&self) -> bool {
        self.settings.sources_collapsed
    }

    /// Lists both panes again from the catalog the store holds, keeping the chosen source.
    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.store.upgrade() else {
            return;
        };
        let (current, on_default, default, loads, catalog) = {
            let store = store.read(cx);
            let default = store.default_model().map(|spec| {
                let name = store
                    .catalog()
                    .and_then(|catalog| catalog.find(spec))
                    .map_or_else(|| spec.model.clone(), |model| model.name.clone());
                (spec.clone(), name)
            });
            (
                store.next_model().cloned(),
                store.uses_default_model(),
                default,
                store.catalog_revision(),
                store.catalog().is_some(),
            )
        };
        self.current = current;
        self.on_default = on_default;
        self.default = default;
        self.loads = loads;
        if self.source.is_none() && catalog {
            self.source = Some(self.initial_source(cx));
        }
        self.list_sources(cx);
        self.source_selected = self.source_position();
        self.list_models(cx);
        self.select_first_model();
        cx.notify();
    }

    /// The source of the model of the next turn, or the first source.
    fn initial_source(&self, cx: &App) -> SourceKey {
        let catalog = self.catalog(cx);
        let sources = catalog
            .map(|catalog| catalog.sources.as_slice())
            .unwrap_or_default();
        self.current
            .as_ref()
            .and_then(|spec| sources.iter().find(|source| source.id == spec.provider))
            .or_else(|| sources.first())
            .map_or(SourceKey::Favorites, |source| {
                SourceKey::Source(source.id.clone())
            })
    }

    fn catalog<'a>(&self, cx: &'a App) -> Option<&'a ModelCatalog> {
        self.store
            .upgrade()
            .and_then(|store| store.read(cx).catalog())
    }

    fn query(editor: &Entity<Editor>, cx: &App) -> String {
        editor
            .read(cx)
            .text(cx)
            .split_whitespace()
            .collect::<String>()
    }

    fn list_sources(&mut self, cx: &App) {
        let query = Self::query(&self.sources_editor, cx);
        let Some(catalog) = self.catalog(cx) else {
            self.source_rows = Vec::new();
            return;
        };
        let matches = |name: &str| search_rank(&query, name).is_some();
        let source_row = |source: &CatalogSource| SourceRow::Source {
            key: SourceKey::Source(source.id.clone()),
            name: source.name.clone(),
            icon: provider_icon(Some(&source.id)),
        };
        let mut rows = vec![SourceRow::Group("model-group-native", TRAMA_AGENT)];
        if matches(FAVORITES) {
            rows.push(SourceRow::Source {
                key: SourceKey::Favorites,
                name: FAVORITES.to_owned(),
                icon: IconName::Star,
            });
        }
        rows.extend(
            catalog
                .sources
                .iter()
                .filter(|source| !source.agent && matches(&source.name))
                .map(source_row),
        );
        let agents: Vec<_> = catalog
            .sources
            .iter()
            .filter(|source| source.agent && matches(&source.name))
            .map(source_row)
            .collect();
        if !agents.is_empty() {
            rows.push(SourceRow::Group("model-group-agents", OTHER_AGENTS));
            rows.extend(agents);
        }
        self.source_rows = rows;
    }

    fn source_position(&self) -> Option<usize> {
        self.source_rows.iter().position(
            |row| matches!(row, SourceRow::Source { key, .. } if Some(key) == self.source.as_ref()),
        )
    }

    fn select_first_source(&mut self, cx: &Context<Self>) {
        self.source_selected = self.source_position().or_else(|| {
            self.source_rows
                .iter()
                .position(|row| matches!(row, SourceRow::Source { .. }))
        });
        self.show_selected_source(cx);
    }

    /// The right pane lists the models of the source selected on the left.
    fn show_selected_source(&mut self, cx: &Context<Self>) {
        if let Some(SourceRow::Source { key, .. }) = self
            .source_selected
            .and_then(|row| self.source_rows.get(row))
            && Some(key) != self.source.as_ref()
        {
            self.source = Some(key.clone());
            self.list_models(cx);
            self.select_first_model();
        }
    }

    fn list_models(&mut self, cx: &App) {
        let query = Self::query(&self.models_editor, cx);
        let Some(catalog) = self.catalog(cx) else {
            self.model_rows = vec![ModelRow::Note(
                "model-catalog-loading".to_owned(),
                MODELS_LOADING.to_owned(),
            )];
            return;
        };
        let favorites = self.favorite_rows(catalog, &query);
        let home = self
            .default
            .as_ref()
            .and_then(|(spec, _)| default_source(catalog, spec));
        let default_in = |source: &CatalogSource| {
            self.default
                .as_ref()
                .filter(|_| home == Some(source.id.as_str()))
        };
        let rows =
            if self.settings.sources_collapsed {
                let mut rows = favorites;
                for source in &catalog.sources {
                    rows.extend(source_rows(source, &query, true, default_in(source)));
                }
                rows
            } else {
                match &self.source {
                    Some(SourceKey::Source(id)) => {
                        let source = catalog.sources.iter().find(|source| &source.id == id);
                        let mut rows: Vec<ModelRow> = favorites
                        .into_iter()
                        .filter(|row| {
                            !matches!(row, ModelRow::Model { spec, .. } if &spec.provider != id)
                        })
                        .collect();
                        if rows.len() == 1 {
                            rows.clear();
                        }
                        rows.extend(source.into_iter().flat_map(|source| {
                            source_rows(source, &query, false, default_in(source))
                        }));
                        rows
                    }
                    Some(SourceKey::Favorites) | None if favorites.len() > 1 => favorites,
                    Some(SourceKey::Favorites) | None if query.is_empty() => vec![ModelRow::Note(
                        "model-no-favorites".to_owned(),
                        NO_FAVORITES.to_owned(),
                    )],
                    Some(SourceKey::Favorites) | None => Vec::new(),
                }
            };
        let models = rows.iter().filter(|row| row.choosable()).count();
        self.model_rows = if models == 0 && !query.is_empty() {
            vec![ModelRow::Note(
                "model-no-matches".to_owned(),
                NO_MATCHING_MODELS.to_owned(),
            )]
        } else if rows.is_empty() {
            vec![ModelRow::Note(
                "model-catalog-empty".to_owned(),
                NO_MODELS.to_owned(),
            )]
        } else {
            rows
        };
    }

    /// "Favorites" with the favorites the catalog lists that match the query, or nothing.
    fn favorite_rows(&self, catalog: &ModelCatalog, query: &str) -> Vec<ModelRow> {
        let mut matches: Vec<_> = self
            .settings
            .favorites
            .iter()
            .filter_map(|favorite| catalog.find(&favorite.spec()))
            .filter_map(|model| rank(query, model).map(|rank| (rank, model)))
            .collect();
        if matches.is_empty() {
            return Vec::new();
        }
        matches.sort_by_key(|(rank, _)| *rank);
        std::iter::once(ModelRow::Header(
            "model-section-favorites".to_owned(),
            FAVORITES.to_owned(),
        ))
        .chain(matches.into_iter().map(|(_, model)| ModelRow::Model {
            spec: model.spec.clone(),
            name: model.name.clone(),
            detail: None,
            favorite_section: true,
        }))
        .collect()
    }

    fn select_first_model(&mut self) {
        let models = || {
            self.model_rows
                .iter()
                .enumerate()
                .filter(|(_, row)| row.choosable())
        };
        self.model_selected = models()
            .find(|(_, row)| self.is_current_row(row))
            .or_else(|| models().next())
            .map(|(at, _)| at);
        self.models_scroll
            .scroll_to_item(self.model_selected.unwrap_or(0));
    }

    /// Whether the next turn runs on this model of its own choice; on the default model, only
    /// the "Default" row is current.
    fn is_current_model(&self, spec: &ModelSpec) -> bool {
        !self.on_default
            && self.current.as_ref().is_some_and(|current| {
                current.provider == spec.provider && current.model == spec.model
            })
    }

    fn is_current_row(&self, row: &ModelRow) -> bool {
        match row {
            ModelRow::Model { spec, .. } => self.is_current_model(spec),
            ModelRow::Default { .. } => self.on_default,
            _ => false,
        }
    }

    /// ⇥ and ⇧⇥: the focus goes to the other search; with the sources collapsed, it stays.
    pub fn toggle_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.sources_collapsed {
            return;
        }
        self.pane = match self.pane {
            Pane::Sources => Pane::Models,
            Pane::Models => Pane::Sources,
        };
        window.focus(&self.focus_handle(cx), cx);
        cx.notify();
    }

    /// ⌘B: collapses the sources pane or shows it, and remembers the layout in the settings.
    pub fn toggle_sources(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let collapsed = !self.settings.sources_collapsed;
        self.settings.sources_collapsed = collapsed;
        model_picker_settings::set_sources_collapsed(&self.settings_file, collapsed);
        if collapsed && self.pane == Pane::Sources {
            self.pane = Pane::Models;
            window.focus(&self.focus_handle(cx), cx);
        }
        self.list_models(cx);
        self.select_first_model();
        cx.notify();
    }

    /// Stars the model or takes its star away.
    pub fn toggle_favorite(&mut self, spec: &ModelSpec, cx: &mut Context<Self>) {
        model_picker_settings::toggle_favorite(&self.settings_file, spec);
        self.settings = ModelPickerSettings::load(&self.settings_file);
        self.list_models(cx);
        cx.notify();
    }

    fn move_selection(&mut self, forward: bool, cx: &mut Context<Self>) {
        match self.pane {
            Pane::Sources => {
                let selectable = |row: &SourceRow| matches!(row, SourceRow::Source { .. });
                if let Some(next) = step(
                    self.source_selected,
                    self.source_rows.len(),
                    forward,
                    |at| selectable(&self.source_rows[at]),
                ) {
                    self.source_selected = Some(next);
                    self.sources_scroll.scroll_to_item(next);
                    self.show_selected_source(cx);
                }
            }
            Pane::Models => {
                if let Some(next) =
                    step(self.model_selected, self.model_rows.len(), forward, |at| {
                        self.model_rows[at].choosable()
                    })
                {
                    self.model_selected = Some(next);
                    self.models_scroll.scroll_to_item(next);
                }
            }
        }
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.pane {
            Pane::Sources => {
                self.pane = Pane::Models;
                window.focus(&self.focus_handle(cx), cx);
                cx.notify();
            }
            Pane::Models => {
                if let Some(at) = self.model_selected {
                    self.choose(at, cx);
                }
            }
        }
    }

    fn choose(&self, row: usize, cx: &mut Context<Self>) {
        match self.model_rows.get(row) {
            Some(ModelRow::Model { spec, .. }) => {
                if !self.is_current_model(spec) {
                    let spec = spec.clone();
                    self.store
                        .update(cx, |store, cx| store.choose_model(spec, cx))
                        .ok();
                }
            }
            Some(ModelRow::Default { .. }) => {
                if !self.on_default {
                    self.store
                        .update(cx, ThreadStore::choose_default_model)
                        .ok();
                }
            }
            _ => return,
        }
        cx.emit(DismissEvent);
    }

    fn choose_source(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.source_selected = Some(row);
        self.show_selected_source(cx);
        self.pane = Pane::Models;
        window.focus(&self.focus_handle(cx), cx);
        cx.notify();
    }

    fn render_source_row(&self, at: usize, cx: &Context<Self>) -> AnyElement {
        match &self.source_rows[at] {
            SourceRow::Group(selector, title) => {
                let selector = *selector;
                div()
                    .debug_selector(move || selector.to_owned())
                    .px_2()
                    .pt_1p5()
                    .pb_0p5()
                    .child(
                        Label::new(*title)
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    )
                    .into_any_element()
            }
            SourceRow::Source { key, name, icon } => {
                let selector = key.selector();
                let selected = self.source_selected == Some(at);
                h_flex()
                    .id(("model-source-row", at))
                    .debug_selector(move || selector)
                    .px_2()
                    .py_1()
                    .gap_1p5()
                    .rounded_sm()
                    .cursor_pointer()
                    .when(selected, |this| this.bg(color(style::ROW_SELECTED)))
                    .hover(|this| this.bg(color(style::ROW_HOVER)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.choose_source(at, window, cx);
                    }))
                    .child(Icon::new(*icon).size(IconSize::Small).color(Color::Muted))
                    .child(Label::new(name.clone()).size(LabelSize::Small))
                    .into_any_element()
            }
        }
    }

    fn render_model_row(&self, at: usize, cx: &Context<Self>) -> AnyElement {
        match &self.model_rows[at] {
            ModelRow::Header(selector, title) => {
                let selector = selector.clone();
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
            ModelRow::Note(selector, text) => {
                let selector = selector.clone();
                div()
                    .debug_selector(move || selector)
                    .px_2()
                    .py_1()
                    .max_w(px(PANE_WIDTH))
                    .child(
                        Label::new(text.clone())
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                    .into_any_element()
            }
            ModelRow::Failure { source, reason } => self.render_failure(source, reason, cx),
            ModelRow::Loading(source) => render_loading(format!("model-source-loading-{source}")),
            ModelRow::Model {
                spec,
                name,
                detail,
                favorite_section,
            } => {
                let selector = if *favorite_section {
                    format!("model-favorite-{spec}")
                } else {
                    format!("model-{spec}")
                };
                let favorite = self.settings.is_favorite(spec);
                let star = spec.clone();
                let star_selector = format!("{selector}-star");
                let detail = detail
                    .clone()
                    .map(|detail| (detail, format!("{selector}-detail")));
                self.render_choice(at, selector, name, detail, cx)
                    .child(
                        div()
                            .id(("model-star", at))
                            .debug_selector(move || star_selector)
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.toggle_favorite(&star, cx);
                            }))
                            .child(
                                Icon::new(if favorite {
                                    IconName::StarFilled
                                } else {
                                    IconName::Star
                                })
                                .size(IconSize::XSmall)
                                .color(if favorite {
                                    Color::Accent
                                } else {
                                    Color::Disabled
                                }),
                            ),
                    )
                    .into_any_element()
            }
            ModelRow::Default { spec, name } => {
                let detail = Some((name.clone(), format!("model-default-detail-{spec}")));
                self.render_choice(at, "model-default".to_owned(), DEFAULT, detail, cx)
                    .into_any_element()
            }
        }
    }

    /// The failure of a source's models: the reason after "Failed to load models:", and "Retry",
    /// which checks an agent again and reads the catalog again.
    fn render_failure(&self, source: &str, reason: &str, cx: &Context<Self>) -> AnyElement {
        if self
            .store
            .upgrade()
            .is_some_and(|store| store.read(cx).retrying_source() == Some(source))
        {
            return render_loading(format!("model-source-retrying-{source}"));
        }
        let selector = format!("model-source-failure-{source}");
        let retry_selector = format!("model-source-retry-{source}");
        let id = source.to_owned();
        v_flex()
            .debug_selector(move || selector)
            .px_2()
            .py_1()
            .gap_1()
            .max_w(px(PANE_WIDTH))
            .child(
                h_flex()
                    .gap_1p5()
                    .items_start()
                    .child(
                        Icon::new(IconName::Warning)
                            .size(IconSize::Small)
                            .color(Color::Warning),
                    )
                    .child(
                        Label::new(format!("{FAILED_TO_LOAD_MODELS} {reason}"))
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
            )
            .child(
                div().debug_selector(move || retry_selector).child(
                    Button::new(SharedString::from(format!("retry-{id}")), RETRY)
                        .size(ButtonSize::Compact)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.retry(&id, cx);
                        })),
                ),
            )
            .into_any_element()
    }

    fn retry(&self, source: &str, cx: &mut Context<Self>) {
        if let Some(store) = self.store.upgrade() {
            store.update(cx, |store, cx| store.retry_source(source, cx));
            cx.notify();
        }
    }

    /// A row the person can choose: the name, the detail muted in parentheses, as "Default (Opus
    /// 5.5)" of print 36, and the check on the model of the next turn.
    fn render_choice(
        &self,
        at: usize,
        selector: String,
        name: &str,
        detail: Option<(String, String)>,
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let selected = self.model_selected == Some(at);
        let current = self.is_current_row(&self.model_rows[at]);
        let check_selector = format!("{selector}-check");
        h_flex()
            .id(("model-row", at))
            .debug_selector(move || selector)
            .px_2()
            .py_1()
            .gap_1p5()
            .rounded_sm()
            .cursor_pointer()
            .when(selected, |this| this.bg(color(style::ROW_SELECTED)))
            .hover(|this| this.bg(color(style::ROW_HOVER)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.choose(at, cx);
            }))
            .child(
                h_flex()
                    .flex_1()
                    .gap_1()
                    .child(Label::new(name.to_owned()).size(LabelSize::Small))
                    .when_some(detail, |this, (detail, selector)| {
                        this.child(
                            div().debug_selector(move || selector).child(
                                Label::new(format!("({detail})"))
                                    .size(LabelSize::Small)
                                    .color(Color::Muted),
                            ),
                        )
                    }),
            )
            .when(current, |this| {
                this.child(
                    div().debug_selector(move || check_selector).child(
                        Icon::new(IconName::Check)
                            .size(IconSize::XSmall)
                            .color(Color::Accent),
                    ),
                )
            })
    }

    fn search(editor: &Entity<Editor>, hint: Option<&'static str>) -> impl IntoElement {
        h_flex()
            .px_2()
            .py_1p5()
            .gap_1()
            .border_b_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(div().flex_1().child(editor.clone()))
            .when_some(hint, |this, hint| {
                this.child(
                    div()
                        .px_1()
                        .rounded_sm()
                        .bg(color(style::ROW_SELECTED))
                        .child(Label::new(hint).size(LabelSize::XSmall).color(Color::Muted)),
                )
            })
    }

    fn render_sources(&self, cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .debug_selector(|| "model-picker-sources".to_owned())
            .w(px(PANE_WIDTH))
            .h_full()
            .border_r_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(Self::search(&self.sources_editor, Some("tab")))
            .child(
                v_flex()
                    .id("model-picker-source-rows")
                    .flex_1()
                    .overflow_y_scroll()
                    .track_scroll(&self.sources_scroll)
                    .p_1()
                    .children((0..self.source_rows.len()).map(|at| self.render_source_row(at, cx))),
            )
            .child(
                h_flex()
                    .justify_end()
                    .p_1()
                    .border_t_1()
                    .border_color(color(style::BORDER_VARIANT))
                    .child(
                        IconButton::new(
                            "model-picker-collapse-sources",
                            IconName::ThreadsSidebarLeftOpen,
                        )
                        .icon_size(IconSize::Small)
                        .icon_color(Color::Muted)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_sources(window, cx);
                        })),
                    ),
            )
    }

    fn render_models(&self, cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .debug_selector(|| "model-picker-models".to_owned())
            .w(px(PANE_WIDTH))
            .h_full()
            .child(Self::search(&self.models_editor, None))
            .child(
                v_flex()
                    .id("model-picker-model-rows")
                    .debug_selector(|| "search-menu-rows".to_owned())
                    .flex_1()
                    .overflow_y_scroll()
                    .track_scroll(&self.models_scroll)
                    .p_1()
                    .children((0..self.model_rows.len()).map(|at| self.render_model_row(at, cx))),
            )
    }
}

/// The native source whose "Models" the "Default" row heads (L187): the one listing the default
/// model, or the first native source when the default is absent or belongs to an external agent.
fn default_source<'a>(catalog: &'a ModelCatalog, default: &ModelSpec) -> Option<&'a str> {
    let mut native = catalog.sources.iter().filter(|source| !source.agent);
    native
        .clone()
        .find(|source| {
            source.id == default.provider
                && source
                    .models
                    .iter()
                    .any(|model| model.spec.model == default.model)
        })
        .or_else(|| native.next())
        .map(|source| source.id.as_str())
}

/// "Loading models…" of a source whose models are on their way, or that "Retry" reads again.
fn render_loading(selector: String) -> AnyElement {
    div()
        .debug_selector(move || selector)
        .px_2()
        .py_1()
        .child(
            Label::new(LOADING_MODELS)
                .size(LabelSize::Small)
                .color(Color::Muted),
        )
        .into_any_element()
}

/// The rows of a source's models that match the query, under "Models", or, with `titled`, under
/// the source's name; its failure, if any, comes first. "Default" heads the models when the source
/// is the default's (`default`), and the agent's own `default` choice heads an agent's.
fn source_rows(
    source: &CatalogSource,
    query: &str,
    titled: bool,
    default: Option<&(ModelSpec, String)>,
) -> Vec<ModelRow> {
    let mut matches: Vec<_> = source
        .models
        .iter()
        .filter_map(|model| rank(query, model).map(|rank| (rank, model)))
        .collect();
    let default =
        default.filter(|(_, name)| search_rank(query, &format!("{DEFAULT} ({name})")).is_some());
    if matches.is_empty()
        && default.is_none()
        && (!query.is_empty() || (titled && source.failure.is_none() && !source.loading))
    {
        return Vec::new();
    }
    matches.sort_by_key(|(rank, model)| (!is_agent_default(source, model), *rank));
    let mut rows = vec![if titled {
        ModelRow::Header(
            format!("model-header-{}", source.id),
            source_title(&source.name, source.agent),
        )
    } else {
        ModelRow::Header("model-section-models".to_owned(), MODELS.to_owned())
    }];
    if source.loading {
        rows.push(ModelRow::Loading(source.id.clone()));
    }
    if let Some(failure) = &source.failure {
        rows.push(ModelRow::Failure {
            source: source.id.clone(),
            reason: failure.clone(),
        });
    }
    rows.extend(default.map(|(spec, name)| ModelRow::Default {
        spec: spec.clone(),
        name: name.clone(),
    }));
    rows.extend(matches.into_iter().map(|(_, model)| {
        ModelRow::Model {
            spec: model.spec.clone(),
            name: model.name.clone(),
            detail: is_agent_default(source, model)
                .then(|| model.description.clone())
                .flatten(),
            favorite_section: false,
        }
    }));
    rows
}

/// Whether the model is the `default` choice an external agent announces (L187).
fn is_agent_default(source: &CatalogSource, model: &trama_runtime::CatalogModel) -> bool {
    source.agent && model.spec.model == AGENT_DEFAULT
}

/// The header of a source: the provider's name, as "`ChatGPT` Subscription" (#226), or the agent's
/// name as the reference groups it, as "Codex (ACP)".
fn source_title(name: &str, agent: bool) -> String {
    if agent {
        format!("{name} (ACP)")
    } else {
        name.to_owned()
    }
}

fn rank(
    query: &str,
    model: &trama_runtime::CatalogModel,
) -> Option<(std::cmp::Reverse<i32>, usize)> {
    search_rank(query, &model.name)
        .into_iter()
        .chain(search_rank(query, &model.spec.to_string()))
        .min()
}

/// The next row from `from` that `selectable` takes, forward or back.
fn step(
    from: Option<usize>,
    count: usize,
    forward: bool,
    selectable: impl Fn(usize) -> bool,
) -> Option<usize> {
    match (from, forward) {
        (Some(row), true) => (row + 1..count).find(|row| selectable(*row)),
        (Some(row), false) => (0..row).rev().find(|row| selectable(*row)),
        (None, _) => (0..count).find(|row| selectable(*row)),
    }
}

impl Render for ModelPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .key_context(MODEL_PICKER_CONTEXT)
            .debug_selector(|| "model-picker".to_owned())
            .on_action(cx.listener(|this, _: &menu::SelectNext, _, cx| {
                this.move_selection(true, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::SelectPrevious, _, cx| {
                this.move_selection(false, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::Confirm, window, cx| {
                this.confirm(window, cx);
            }))
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(DismissEvent)))
            .on_action(cx.listener(|this, _: &ToggleModelPickerPane, window, cx| {
                this.toggle_pane(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &ToggleModelPickerSources, window, cx| {
                    this.toggle_sources(window, cx);
                }),
            )
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
            .h(px(PANE_HEIGHT))
            .occlude()
            .rounded_md()
            .bg(color(style::ELEMENT_BACKGROUND))
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .text_color(color(style::TEXT))
            .when(!self.settings.sources_collapsed, |this| {
                this.child(self.render_sources(cx))
            })
            .child(self.render_models(cx))
    }
}
