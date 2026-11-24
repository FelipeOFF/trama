//! Os turnos abertos de outras threads com a reserva viva (K04 do M5b) e as threads que dividem o
//! checkout de um turno (K05): a reserva que vence, a família da thread, a raiz com os
//! repositórios internos e o ambiente remoto citado nos dois turnos.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common::{self, START, git, model, text};

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tempfile::TempDir;
use trama_core::external::SessionId;
use trama_core::{
    CheckoutId, FixedClock, LeaseOwnerId, Thread, ThreadId, Timestamp, Turn, TurnState,
};
use trama_db::{CheckoutThread, Db, IsolationKind, NewPiece, TurnEnvironments};

const TTL: Duration = Duration::from_secs(30);

struct Env {
    dir: TempDir,
    clock: Arc<FixedClock>,
    db: Db,
}

fn env() -> Env {
    let (dir, clock, db) = common::temp_db();
    Env { dir, clock, db }
}

impl Env {
    fn path_of(&self, name: &str) -> PathBuf {
        fs::canonicalize(self.dir.path()).unwrap().join(name)
    }

    fn folder(&self, name: &str) -> PathBuf {
        let path = self.path_of(name);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn repo(&self, name: &str) -> PathBuf {
        let repo = self.folder(name);
        git(&repo, &["init", "-q"]);
        repo
    }

    fn checkout(&mut self, path: &Path) -> CheckoutId {
        self.db.open_workspace(path).unwrap().checkout.id
    }

    fn thread(&mut self, checkout: CheckoutId, title: Option<&str>) -> Thread {
        self.db.create_thread(checkout, title).unwrap()
    }

    /// Um turno aberto na thread, reservado agora por um dono novo.
    fn open(&mut self, thread: &Thread) -> Turn {
        let version = self.db.thread(thread.id).unwrap().mutation_version;
        let (turn, _) = self
            .db
            .submit_prompt(thread.id, text("oi"), model(), version)
            .unwrap()
            .turn()
            .unwrap();
        self.db
            .claim_turn(turn.id, LeaseOwnerId::new(), TTL)
            .unwrap();
        turn
    }

    /// A thread filha de `mother` para a sessão, com um turno aberto e reservado.
    fn child(&mut self, mother: &Thread, session: &str) -> (Thread, Turn) {
        let version = self.db.thread(mother.id).unwrap().mutation_version;
        let child = self
            .db
            .child_thread(mother.id, &SessionId::new(session), version)
            .unwrap();
        let turn = self.open(&child);
        (child, turn)
    }

    fn cite(&mut self, turn: &Turn, environments: &[&str]) {
        self.db
            .record_turn_environments(
                turn.id,
                &TurnEnvironments {
                    environments: environments.iter().map(|name| (*name).to_owned()).collect(),
                    principal: environments[0].to_owned(),
                    divergences: Vec::new(),
                    block: None,
                },
            )
            .unwrap();
    }

    fn others(&self, turn: &Turn) -> Vec<CheckoutThread> {
        self.db.checkout_threads(turn.id).unwrap()
    }
}

fn ids(found: &[CheckoutThread]) -> Vec<ThreadId> {
    found.iter().map(|thread| thread.thread).collect()
}

#[test]
fn another_thread_with_an_open_turn_in_the_same_checkout_shows_up_with_its_title() {
    let mut env = env();
    let project = env.folder("projeto");
    let checkout = env.checkout(&project);
    let first = env.thread(checkout, Some("Refatora o parser"));
    let second = env.thread(checkout, None);
    env.open(&first);
    let mine = env.open(&second);

    let found = env.others(&mine);

    assert_eq!(
        found,
        [CheckoutThread {
            thread: first.id,
            title: Some("Refatora o parser".to_owned()),
            same_folder: true,
            remotes: Vec::new(),
        }]
    );
}

#[test]
fn a_turn_whose_reservation_expired_or_that_finished_leaves_the_list() {
    let mut env = env();
    let project = env.folder("projeto");
    let checkout = env.checkout(&project);
    let dead = env.thread(checkout, Some("morta"));
    let done = env.thread(checkout, Some("terminada"));
    let mine = env.thread(checkout, None);
    env.open(&dead);
    let finished = env.open(&done);
    let version = env.db.thread(done.id).unwrap().mutation_version;
    env.db
        .advance_turn(finished.id, TurnState::Cancelled, None, version)
        .unwrap();
    env.clock.advance(20_000);
    let turn = env.open(&mine);

    assert_eq!(ids(&env.others(&turn)), [dead.id]);
    env.clock.advance(10_000);
    assert_eq!(
        ids(&env.others(&turn)),
        [dead.id],
        "a reserva vale até o prazo"
    );
    env.clock.advance(1);
    assert_eq!(env.others(&turn), [], "a reserva venceu");
    assert_eq!(
        env.db
            .live_open_turns(None)
            .unwrap()
            .iter()
            .map(|live| live.thread)
            .collect::<Vec<_>>(),
        [mine.id],
        "o turno de um processo morto não conta como aberto"
    );
}

#[test]
fn a_turn_nobody_reserved_counts_for_thirty_seconds_after_it_opened() {
    let mut env = env();
    let project = env.folder("projeto");
    let checkout = env.checkout(&project);
    let other = env.thread(checkout, Some("sem reserva"));
    let version = other.mutation_version;
    env.db
        .submit_prompt(other.id, text("oi"), model(), version)
        .unwrap();
    let mine = env.thread(checkout, None);
    let turn = env.open(&mine);

    env.clock.advance(30_000);
    assert_eq!(ids(&env.others(&turn)), [other.id]);
    env.clock.advance(1);
    assert_eq!(env.others(&turn), []);
}

#[test]
fn the_mother_and_the_children_of_the_thread_stay_out_and_another_family_shows_once_by_its_root() {
    let mut env = env();
    let project = env.folder("projeto");
    let checkout = env.checkout(&project);
    let mother = env.thread(checkout, Some("mãe"));
    let mother_turn = env.open(&mother);
    let (child, child_turn) = env.child(&mother, "sub-1");
    let (_, grandchild_turn) = env.child(&child, "sub-2");
    let stranger = env.thread(checkout, Some("de fora"));
    env.open(&stranger);
    let (_, _) = env.child(&stranger, "sub-3");

    for turn in [&mother_turn, &child_turn, &grandchild_turn] {
        assert_eq!(ids(&env.others(turn)), [stranger.id], "{turn:?}");
    }
    let live = env.db.live_open_turns(Some(child.id)).unwrap();
    assert_eq!(live.len(), 2, "{live:?}");
    assert!(
        live.iter().all(|turn| turn.family == stranger.id),
        "{live:?}"
    );
}

#[test]
fn the_root_with_inner_repositories_overlaps_each_of_them_but_two_inner_repositories_do_not() {
    let mut env = env();
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    let web = env.repo("acme/web");
    let at_root = env.checkout(&root);
    let at_api = env.checkout(&api);
    let at_web = env.checkout(&web);
    let root_thread = env.thread(at_root, Some("raiz"));
    let api_thread = env.thread(at_api, Some("api"));
    let web_thread = env.thread(at_web, Some("web"));
    let root_turn = env.open(&root_thread);
    let api_turn = env.open(&api_thread);
    let web_turn = env.open(&web_thread);

    assert_eq!(ids(&env.others(&root_turn)), [api_thread.id, web_thread.id]);
    assert_eq!(ids(&env.others(&api_turn)), [root_thread.id]);
    assert_eq!(ids(&env.others(&web_turn)), [root_thread.id]);
}

#[test]
fn an_isolated_copy_in_the_hidden_folder_of_the_workspace_does_not_share_the_root() {
    let mut env = env();
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    git(&api, &["commit", "-q", "--allow-empty", "-m", "inicio"]);
    let at_root = env.checkout(&root);
    let at_api = env.checkout(&api);
    let copy = env.path_of("acme/.trama-wt/refatora/api");
    git(
        &api,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "trama/refatora",
            copy.to_str().unwrap(),
        ],
    );
    let at_copy = env.checkout(&copy);
    assert_eq!(env.db.checkout(at_copy).unwrap().root, copy);
    let root_thread = env.thread(at_root, Some("raiz"));
    let api_thread = env.thread(at_api, Some("api"));
    let copy_thread = env.thread(at_copy, Some("cópia"));
    let root_turn = env.open(&root_thread);
    env.open(&api_thread);
    let copy_turn = env.open(&copy_thread);

    assert_eq!(ids(&env.others(&root_turn)), [api_thread.id]);
    assert_eq!(ids(&env.others(&copy_turn)), []);
}

#[test]
fn an_isolated_thread_of_a_virtual_workspace_shares_its_pieces_not_the_members() {
    let mut env = env();
    let trama = env.folder("Projects/trama");
    let opened = env
        .db
        .create_virtual_workspace("espalhado", &env.path_of("home/workspaces"))
        .unwrap();
    env.db
        .set_members(opened.workspace.id, &[("trama".to_owned(), trama)])
        .unwrap();
    let member = env.db.members(opened.workspace.id).unwrap()[0].checkout;
    let isolated = env.thread(opened.checkout.id, Some("isolada"));
    let local = env.thread(member, Some("local"));
    let isolated_turn = env.open(&isolated);
    let local_turn = env.open(&local);
    assert_eq!(ids(&env.others(&isolated_turn)), [local.id]);

    let copy = env.folder("copias/isolada");
    let piece = env.folder("copias/isolada/trama");
    let at_piece = env.checkout(&piece);
    env.db
        .record_isolation(
            isolated.id,
            opened.checkout.id,
            &copy,
            None,
            &[NewPiece {
                label: "trama".to_owned(),
                origin: member,
                checkout: at_piece,
                root: piece,
                kind: IsolationKind::Timeline,
                branch: None,
                timeline: None,
            }],
        )
        .unwrap();

    assert_eq!(ids(&env.others(&isolated_turn)), []);
    assert_eq!(ids(&env.others(&local_turn)), []);
}

#[test]
fn two_turns_of_the_workspace_that_cite_the_same_remote_environment_warn_each_other() {
    let mut env = env();
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    let web = env.repo("acme/web");
    env.checkout(&root);
    let at_api = env.checkout(&api);
    let at_web = env.checkout(&web);
    let api_thread = env.thread(at_api, Some("api"));
    let web_thread = env.thread(at_web, Some("web"));
    let api_turn = env.open(&api_thread);
    let web_turn = env.open(&web_thread);
    env.cite(&api_turn, &["vps", "localmachine", "outra"]);
    env.cite(&web_turn, &["localmachine"]);
    assert_eq!(env.others(&api_turn), [], "só o @localmachine em comum");

    env.cite(&web_turn, &["outra", "vps"]);

    assert_eq!(
        env.others(&api_turn),
        [CheckoutThread {
            thread: web_thread.id,
            title: Some("web".to_owned()),
            same_folder: false,
            remotes: vec!["vps".to_owned(), "outra".to_owned()],
        }]
    );
    assert_eq!(
        env.others(&web_turn)[0].remotes,
        ["outra".to_owned(), "vps".to_owned()]
    );
}

#[test]
fn a_thread_of_another_workspace_never_shows_up() {
    let mut env = env();
    let first = env.folder("um");
    let second = env.folder("dois");
    let at_first = env.checkout(&first);
    let at_second = env.checkout(&second);
    let mine = env.thread(at_first, None);
    let other = env.thread(at_second, Some("outra"));
    let turn = env.open(&mine);
    let theirs = env.open(&other);
    env.cite(&turn, &["vps"]);
    env.cite(&theirs, &["vps"]);

    assert_eq!(env.others(&turn), []);
    assert_eq!(env.db.live_open_turns(None).unwrap().len(), 2);
}

#[test]
fn each_live_turn_comes_with_its_state_and_its_place() {
    let mut env = env();
    let project = env.folder("projeto");
    let checkout = env.checkout(&project);
    let pending = env.thread(checkout, Some("pendente"));
    let waiting = env.thread(checkout, None);
    let pending_turn = env.open(&pending);
    let waiting_turn = env.open(&waiting);
    let resume_at = Timestamp::from_millis(START.as_millis() + 3_600_000);
    for state in [TurnState::Streaming, TurnState::Waiting { resume_at }] {
        let version = env.db.thread(waiting.id).unwrap().mutation_version;
        env.db
            .advance_turn(waiting_turn.id, state, None, version)
            .unwrap();
    }
    env.cite(&pending_turn, &["vps"]);

    let live = env.db.live_open_turns(None).unwrap();

    assert_eq!(
        live.iter()
            .map(|turn| (turn.turn, turn.thread, turn.family, turn.state.clone()))
            .collect::<Vec<_>>(),
        [
            (pending_turn.id, pending.id, pending.id, TurnState::Pending),
            (
                waiting_turn.id,
                waiting.id,
                waiting.id,
                TurnState::Waiting { resume_at }
            ),
        ]
    );
    assert_eq!(live[0].family_title.as_deref(), Some("pendente"));
    assert_eq!(live[1].family_title, None);
    assert!(
        live.iter()
            .all(|turn| turn.checkout == checkout && turn.root == project)
    );
    assert_eq!(live[0].workspace, live[1].workspace);
    assert_eq!(live[0].environments, ["vps"]);
    assert_eq!(live[1].environments, Vec::<String>::new());
}

#[test]
fn the_isolated_copy_is_dropped_only_while_nobody_works_in_it_since_it_was_seen() {
    let mut env = env();
    let project = env.folder("projeto");
    let origin = env.checkout(&project);
    let thread = env.thread(origin, Some("isolada"));
    let copy = env.folder("copias/isolada");
    env.db
        .record_isolation(thread.id, origin, &copy, None, &[])
        .unwrap();
    let live = |env: &Env| env.db.isolation(thread.id).unwrap().unwrap().is_live();
    let turn = env.open(&thread);
    let seen = env.db.thread(thread.id).unwrap().last_prompted_at;

    assert!(
        !env.db.drop_isolation(thread.id, seen).unwrap(),
        "o turno trabalha na cópia"
    );
    assert!(live(&env));
    let version = env.db.thread(thread.id).unwrap().mutation_version;
    env.db
        .advance_turn(turn.id, TurnState::Cancelled, None, version)
        .unwrap();
    assert!(
        !env.db.drop_isolation(thread.id, None).unwrap(),
        "um prompt depois do que quem recolhe viu"
    );
    assert!(live(&env));

    assert!(env.db.drop_isolation(thread.id, seen).unwrap());
    assert!(!live(&env));
    assert_eq!(env.db.thread(thread.id).unwrap().checkout_id, origin);
}
