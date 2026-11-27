//! The Merge button in the thread's title strip (#153, L06), as the reference's `open-land-menu`
//! (`LandChanges`, "Opens a merge subthread for the current thread."). Its menu lists the
//! thread's land skills, each "Creates a fork that runs the merge skill.". Without one of the
//! person or the project, it runs the skill Trama ships and offers "Create Merge Skill" ("Opens a
//! subthread to create this project's merge skill."). While the search runs it shows "Finding
//! Merge Skills…", after a failure "Retry Finding Merge Skills", and while a turn runs or a draft
//! waits it says why Merge does not start, with the reference's texts.

use gpui::{AnyElement, Entity, WeakEntity};
use ui::prelude::*;
use ui::{ContextMenu, PopoverMenu, Tooltip};

use super::ThreadView;
use crate::thread_store::{MergeSkills, ThreadStore};

/// The reference's label of the button.
pub const MERGE: &str = "Merge";
/// The reference's description of the button's action.
pub const MERGE_DESCRIPTION: &str = "Opens a merge subthread for the current thread.";
/// The entry that runs the built-in skill when the thread has no land skill.
pub const MERGE_CHANGES: &str = "Merge Changes";
/// The reference's description of an entry that runs a skill.
pub const RUNS_MERGE_SKILL: &str = "Creates a fork that runs the merge skill.";
pub const CREATE_MERGE_SKILL: &str = "Create Merge Skill";
pub const CREATE_MERGE_SKILL_DESCRIPTION: &str =
    "Opens a subthread to create this project's merge skill.";
pub const FINDING_MERGE_SKILLS: &str = "Finding Merge Skills…";
pub const FINDING_MERGE_SKILLS_DESCRIPTION: &str = "Checking this thread's available merge skills.";
pub const RETRY_FINDING_MERGE_SKILLS: &str = "Retry Finding Merge Skills";
pub const SKILL_DISCOVERY_FAILED: &str =
    "Skill discovery failed. Try again before creating a thread.";
/// The reference's refusals while the thread is busy.
pub const WAIT_FOR_RESPONSE: &str = "Wait for the current response to finish before running Merge.";
const WAIT_FOR_FORK: &str = "Wait for the subthread to open before running Merge.";
pub const SUBMIT_DRAFT_FIRST: &str = "You have some text typed that you haven't submitted. \
Please submit or delete it before running Merge.";

impl ThreadView {
    /// Whether the Merge button's menu is open.
    pub fn merge_menu_open(&self) -> bool {
        self.merge_menu.is_deployed()
    }

    /// Opens or closes the Merge button's menu. The menu reads the view as it builds, so it
    /// opens after this update.
    pub fn toggle_merge_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.merge_menu.clone();
        window.defer(cx, move |window, cx| handle.toggle(window, cx));
    }

    /// Why Merge cannot start now, as the reference says: a turn runs, or a draft waits.
    pub fn merge_blocker(&self, cx: &App) -> Option<&'static str> {
        let store = self.store.read(cx);
        if store.has_open_turn() {
            Some(WAIT_FOR_RESPONSE)
        } else if store.is_forking() {
            Some(WAIT_FOR_FORK)
        } else if !self.draft_text(cx).trim().is_empty() {
            Some(SUBMIT_DRAFT_FIRST)
        } else {
            None
        }
    }

    /// Merge: opens a land thread that runs the skill, or the built-in one without a name.
    pub fn run_merge(&mut self, skill: Option<String>, cx: &mut Context<Self>) {
        if let Some(blocker) = self.merge_blocker(cx) {
            self.store.update(cx, |store, cx| store.report(blocker, cx));
            return;
        }
        self.store.update(cx, |store, cx| store.land(skill, cx));
    }

    /// "Create Merge Skill": opens a fork that proposes a land skill for the project.
    pub fn create_merge_skill(&mut self, cx: &mut Context<Self>) {
        if let Some(blocker) = self.merge_blocker(cx) {
            self.store.update(cx, |store, cx| store.report(blocker, cx));
            return;
        }
        self.store.update(cx, ThreadStore::create_merge_skill);
    }
}

/// The Merge button of the open thread, with its menu.
pub fn merge_button(view: &Entity<ThreadView>, cx: &App) -> AnyElement {
    let handle = view.read(cx).merge_menu.clone();
    let view = view.downgrade();
    let button = Button::new("open-land-menu", MERGE)
        .start_icon(Icon::new(IconName::GitBranch).size(IconSize::Small))
        .size(ButtonSize::Compact);
    div()
        .debug_selector(|| "open-land-menu".to_owned())
        .child(
            PopoverMenu::new("land-menu-popover")
                .anchor(gpui::Anchor::TopRight)
                .attach(gpui::Anchor::BottomRight)
                .with_handle(handle)
                .menu(move |window, cx| Some(build_menu(&view, window, cx)))
                .trigger_with_tooltip(button, Tooltip::text(MERGE_DESCRIPTION)),
        )
        .into_any_element()
}

fn build_menu(
    view: &WeakEntity<ThreadView>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ContextMenu> {
    let store = view.upgrade().map(|view| view.read(cx).store().clone());
    if let Some(store) = &store {
        store.update(cx, ThreadStore::find_merge_skills);
    }
    let view = view.clone();
    let menu = ContextMenu::build_persistent(window, cx, move |menu, _, cx| {
        let Some(this) = view.upgrade() else {
            return menu;
        };
        let blocker = this.read(cx).merge_blocker(cx);
        let skills = this.read(cx).store().read(cx).merge_skills().clone();
        let mut menu = menu.keep_open_on_confirm(false);
        if let Some(blocker) = blocker {
            return menu.custom_row(move |_, _| note("land-menu-blocked", blocker));
        }
        match skills {
            MergeSkills::Unknown | MergeSkills::Finding => menu.custom_row(|_, _| {
                entry(
                    "land-menu-finding".to_owned(),
                    FINDING_MERGE_SKILLS.into(),
                    FINDING_MERGE_SKILLS_DESCRIPTION.into(),
                )
            }),
            MergeSkills::Failed(_) => failed_entries(menu, view.clone()),
            MergeSkills::Found(skills) => {
                if !skills.iter().any(trama_runtime::MergeSkill::is_project) {
                    menu = builtin_entries(menu, &view);
                }
                for skill in skills {
                    menu = skill_entry(menu, view.clone(), skill);
                }
                menu
            }
        }
    });
    if let Some(store) = store {
        menu.update(cx, |_, cx| {
            cx.observe_in(&store, window, |menu, _, window, cx| {
                menu.rebuild(window, cx);
            })
            .detach();
        });
    }
    menu
}

/// "Skill discovery failed." and "Retry Finding Merge Skills".
fn failed_entries(menu: ContextMenu, view: WeakEntity<ThreadView>) -> ContextMenu {
    menu.custom_row(|_, _| note("land-menu-failed", SKILL_DISCOVERY_FAILED))
        .custom_entry(
            |_, _| {
                entry(
                    "land-menu-retry".to_owned(),
                    RETRY_FINDING_MERGE_SKILLS.into(),
                    SharedString::default(),
                )
            },
            move |_, cx| {
                if let Some(view) = view.upgrade() {
                    let store = view.read(cx).store().clone();
                    store.update(cx, ThreadStore::find_merge_skills);
                }
            },
        )
}

/// Without a land skill: "Merge Changes" with the built-in one, and "Create Merge Skill".
fn builtin_entries(menu: ContextMenu, view: &WeakEntity<ThreadView>) -> ContextMenu {
    let (run, create) = (view.clone(), view.clone());
    menu.custom_entry(
        |_, _| {
            entry(
                format!("land-menu-skill-{}", trama_runtime::BUILTIN_LAND_SKILL),
                MERGE_CHANGES.into(),
                RUNS_MERGE_SKILL.into(),
            )
        },
        move |_, cx| {
            run.update(cx, |view, cx| view.run_merge(None, cx)).ok();
        },
    )
    .separator()
    .custom_entry(
        |_, _| {
            entry(
                "land-menu-create-merge-skill".to_owned(),
                CREATE_MERGE_SKILL.into(),
                CREATE_MERGE_SKILL_DESCRIPTION.into(),
            )
        },
        move |_, cx| {
            create.update(cx, ThreadView::create_merge_skill).ok();
        },
    )
}

/// The entry of a land skill of the thread.
fn skill_entry(
    menu: ContextMenu,
    view: WeakEntity<ThreadView>,
    skill: trama_runtime::MergeSkill,
) -> ContextMenu {
    let name = skill.name.clone();
    menu.custom_entry(
        move |_, _| {
            entry(
                format!("land-menu-skill-{}", skill.name),
                skill.name.clone().into(),
                RUNS_MERGE_SKILL.into(),
            )
        },
        move |_, cx| {
            let name = name.clone();
            view.update(cx, |view, cx| view.run_merge(Some(name), cx))
                .ok();
        },
    )
}

/// An entry of the menu: its label and, below it, what it does.
fn entry(selector: String, label: SharedString, description: SharedString) -> AnyElement {
    v_flex()
        .debug_selector(move || selector)
        .child(Label::new(label))
        .when(!description.is_empty(), |this| {
            this.child(
                Label::new(description)
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
        })
        .into_any_element()
}

/// A line of the menu that only tells something.
fn note(selector: &'static str, text: &'static str) -> AnyElement {
    div()
        .debug_selector(move || selector.to_owned())
        .max_w(px(280.))
        .child(Label::new(text).size(LabelSize::Small).color(Color::Muted))
        .into_any_element()
}
