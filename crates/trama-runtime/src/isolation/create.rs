//! A criação da cópia (K09, K10, K12, K13, K16, K18 e K38): onde ela fica, as peças, a conferência
//! do disco, o prepare e o `WorktreeCreate`.
//!
//! Uma cópia que não pôde nascer inteira não fica pela metade: o que já foi criado sai, e a thread
//! fica em `local`, com o motivo num aviso.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Map;
use tokio::sync::mpsc;
use trama_core::{
    CheckoutId, HookEvent, MachineResource, Thread, ThreadId, TimelineId, TurnId, Vcs,
};
use trama_db::{Db, DbError, IsolatedPiece, Isolation, IsolationKind, NewPiece};
use trama_hooks::Firing;
use trama_llm::CancellationToken;

use super::{
    CheckoutDir, IsolationSettings, PREPARE_TIMEOUT_SETTING as PREPARE_TIMEOUT, existing_ancestor,
    git, slug,
};
use crate::runtime::Inner;
use crate::{RuntimeError, TurnEvent};

/// O nome da pasta oculta dos checkouts isolados dentro de um workspace (K10).
const BESIDE_DIR: &str = trama_core::ISOLATED_BESIDE_DIR;

/// A pasta dos checkouts isolados dentro do diretório da instância.
const CHECKOUTS: &str = "checkouts";

/// Os prepare scripts, na ordem em que são procurados (I23, K12).
const PREPARE: [&str; 2] = [".trama/prepare", ".agents/prepare"];

/// Uma peça a criar.
#[derive(Debug, Clone)]
struct Planned {
    label: String,
    origin: CheckoutId,
    origin_root: PathBuf,
    dir: PathBuf,
    git: bool,
    /// Where the piece of a fork takes its files from (L43), in place of the origin's starting
    /// point: the checkout its origin thread works in, with what it has not committed.
    source: Option<Source>,
    /// What kept the work of the piece when the thread's copy was archived (K13, L53), which the
    /// piece mounts again in place of a new start.
    kept: Option<Kept>,
}

/// What keeps the work of a piece of an archived copy: the branch of its worktree, or the timeline
/// of a piece without git.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Kept {
    Branch(String),
    Timeline(TimelineId),
}

impl Kept {
    /// What keeps the piece's work, if the piece had a branch or a timeline.
    fn of(piece: &IsolatedPiece) -> Option<Self> {
        match piece.kind {
            IsolationKind::Git => piece.branch.clone().map(Self::Branch),
            IsolationKind::Timeline => piece.timeline.map(Self::Timeline),
        }
    }
}

/// The checkout a fork's piece copies, as its origin thread has it now.
#[derive(Debug, Clone)]
struct Source {
    checkout: CheckoutId,
    root: PathBuf,
}

/// A cópia a criar.
#[derive(Debug, Clone)]
struct Plan {
    /// A pasta da cópia.
    base: PathBuf,
    /// A pasta oculta `.trama-wt` do workspace, onde a montagem vale dentro dele.
    managed: Option<PathBuf>,
    /// Se a thread passa a trabalhar na peça da raiz; não na raiz de um workspace virtual, que
    /// troca só os membros.
    works_in_root: bool,
    pieces: Vec<Planned>,
    slug: String,
    /// A pasta do nome curto que esta criação reservou ao lado, que sai se a cópia não nascer.
    reserved: Option<PathBuf>,
}

impl Plan {
    /// Points each piece at what a fork copies: the parent's live piece with the same label, or
    /// the origin itself as the parent works in it.
    fn inherit(&mut self, parent: Option<&Isolation>) {
        for piece in &mut self.pieces {
            let copied = parent
                .and_then(|isolation| {
                    isolation
                        .pieces
                        .iter()
                        .find(|copied| copied.label == piece.label)
                })
                .and_then(|copied| {
                    Some(Source {
                        checkout: copied.checkout?,
                        root: copied.root.clone(),
                    })
                });
            piece.source = Some(copied.unwrap_or_else(|| Source {
                checkout: piece.origin,
                root: piece.origin_root.clone(),
            }));
        }
    }

    /// Points the pieces at where they start: the fork's parent, or what kept the work of the
    /// archived copy; a new thread's copy starts from the origin.
    fn start_from(&mut self, start: &Start) -> Result<(), String> {
        match start {
            Start::Parent(parent) => self.inherit(parent.as_ref()),
            Start::Remount(previous) => self.keep(previous)?,
            Start::Origin | Start::FirstTurn(_) => {}
        }
        Ok(())
    }

    /// Points each piece at what kept its work in the archived copy `previous`, by its label.
    fn keep(&mut self, previous: &Isolation) -> Result<(), String> {
        for archived in &previous.pieces {
            let Some(kept) = Kept::of(archived) else {
                continue;
            };
            let Some(piece) = self.pieces.iter_mut().find(|piece| {
                piece.label == archived.label
                    && piece.origin == archived.origin
                    && piece.git == matches!(kept, Kept::Branch(_))
            }) else {
                return Err(format!(
                    "the origin of the piece {} changed since it was archived",
                    super::PieceLabel::of(&archived.label)
                ));
            };
            piece.kept = Some(kept);
        }
        Ok(())
    }

    /// Checks the sources and disk, then claims the root so rollback only removes this copy.
    async fn reserve(&mut self, inner: &Inner, start: &Start, disk_min: f64) -> Result<(), String> {
        self.start_from(start)?;
        if let Some(free) = free_disk(inner, &self.base).await
            && free < disk_min
        {
            return Err(format!(
                "o disco tem só {free:.1} GiB livres, abaixo do mínimo de {disk_min} GiB de \
                 `machine.disk_min_free_gib`"
            ));
        }
        if self.reserved.as_ref() == Some(&self.base) {
            return Ok(());
        }
        let parent = self.base.parent().map_or(Ok(()), std::fs::create_dir_all);
        parent
            .and_then(|()| std::fs::create_dir(&self.base))
            .map_err(|error| format!("{}: {error}", self.base.display()))
    }

    /// What kept the work of the piece with the label, if it is mounted again.
    fn kept(&self, label: &str) -> Option<&Kept> {
        self.pieces
            .iter()
            .find(|piece| piece.label == label)
            .and_then(|piece| piece.kept.as_ref())
    }

    /// Solta a pasta reservada, quando a cópia não nasce.
    fn release(&self) {
        if let Some(reserved) = &self.reserved {
            let _ = std::fs::remove_dir_all(reserved);
        }
    }
}

/// Cria a cópia do checkout `origin` da thread, se o modo das settings, ou o pedido, isola, e a
/// grava no banco; a thread passa a trabalhar nela. Os avisos vão em `events`. Devolve a cópia,
/// ou `None` quando a thread fica em `local`.
pub async fn create(
    inner: &Arc<Inner>,
    thread: ThreadId,
    title: Option<&str>,
    origin: CheckoutId,
    events: &mpsc::UnboundedSender<TurnEvent>,
) -> Result<Option<Isolation>, RuntimeError> {
    make(inner, thread, title, origin, Start::Origin, events).await
}

/// Creates a project thread's first checkout under the same lock as manual checkout changes.
pub async fn create_for_first_turn(
    inner: &Arc<Inner>,
    (thread, turn): (ThreadId, TurnId),
    title: &str,
    origin: CheckoutId,
    events: &mpsc::UnboundedSender<TurnEvent>,
) -> Result<(), RuntimeError> {
    let _lock = super::wait_checkout_lock(inner, thread).await?;
    if inner
        .db
        .run(move |db| db.isolation(thread))
        .await?
        .is_none()
    {
        make(
            inner,
            thread,
            Some(title),
            origin,
            Start::FirstTurn(turn),
            events,
        )
        .await?;
    }
    Ok(())
}

/// Creates the isolated checkout of the fork `fork` of the thread `parent` (L43): a copy of where
/// `parent` works now, its own copy when it has a live one, with what it has not committed. The
/// copy's origin is the checkout the parent's work goes back to, so archiving the parent leaves
/// the fork's copy and its merge target. A virtual workspace gets a copy of each member as the
/// parent has it, never the original repositories. The notices go in `events`; `None` when the
/// copy could not be made, with the reason in a notice.
pub async fn fork_copy(
    inner: &Arc<Inner>,
    fork: &Thread,
    source: Option<Isolation>,
    events: &mpsc::UnboundedSender<TurnEvent>,
) -> Result<Option<Isolation>, RuntimeError> {
    let origin = source
        .as_ref()
        .map_or(fork.checkout_id, |isolation| isolation.origin);
    make(
        inner,
        fork.id,
        fork.title.as_deref(),
        origin,
        Start::Parent(source),
        events,
    )
    .await
}

/// Mounts again the copy of the archived thread (K13, L53), from `previous`, the copy the archive
/// removed: each piece goes back with what kept its work, the branch of its worktree or its
/// timeline, and a piece whose work was merged and let go starts anew, as a new thread's copy.
/// The notices go in `events`; `None` when the copy could not be made, and the thread stays in
/// `local`.
pub async fn remount(
    inner: &Arc<Inner>,
    thread: &Thread,
    previous: Isolation,
    events: &mpsc::UnboundedSender<TurnEvent>,
) -> Result<Option<Isolation>, RuntimeError> {
    let origin = previous.origin;
    make(
        inner,
        thread.id,
        thread.title.as_deref(),
        origin,
        Start::Remount(previous),
        events,
    )
    .await
}

/// Where a new copy starts.
enum Start {
    /// From the origin, as a new thread's copy, at the origin's commit or the starting branch.
    Origin,
    /// From the origin, published only while this first turn still owns its lease.
    FirstTurn(TurnId),
    /// From where the fork's parent works (L43): its live copy, if it has one, or the origin.
    Parent(Option<Isolation>),
    /// From what kept the work of the copy the archive removed.
    Remount(Isolation),
}

/// Creates the copy of `origin` for the thread, starting as `start` says.
async fn make(
    inner: &Arc<Inner>,
    thread: ThreadId,
    title: Option<&str>,
    origin: CheckoutId,
    start: Start,
    events: &mpsc::UnboundedSender<TurnEvent>,
) -> Result<Option<Isolation>, RuntimeError> {
    let notify = |notice: String| {
        let _ = events.send(TurnEvent::IsolationNotice { notice });
    };
    let (workspace_root, without_project) = inner
        .db
        .run(move |db| {
            let checkout = db.checkout(origin)?;
            Ok((
                db.workspace_root(checkout.workspace_id)?,
                db.is_without_project(checkout.workspace_id)?,
            ))
        })
        .await?;
    if without_project {
        return Err(RuntimeError::WithoutProject { thread });
    }
    let settings = IsolationSettings::read(&inner.live_settings(workspace_root.as_deref())?)?;
    let instance = inner.instance.dir().join(CHECKOUTS);
    let slug = slug(thread, title);
    let wanted = (settings.dir, settings.starting.clone());
    let plan = inner
        .db
        .run(move |db| plan(db, &instance, thread, slug, origin, wanted.0))
        .await?;
    let mut plan = match plan {
        Ok(plan) => plan,
        Err(reason) => {
            notify(super::not_isolated_notice(reason));
            return Ok(None);
        }
    };
    let fallback = |plan: &Plan, reason: String| {
        plan.release();
        notify(super::not_isolated_notice(reason));
        Ok(None)
    };
    if let Err(reason) = plan.reserve(inner, &start, settings.disk_min_gib).await {
        return fallback(&plan, reason);
    }
    let env = git::environment(inner.home.as_deref());
    let made = match build(inner, &plan, &settings, &env, &notify).await {
        Ok(made) => made,
        Err(reason) => return fallback(&plan, reason),
    };
    let ready = prepare_all(
        inner,
        thread,
        (&plan, settings.prepare_timeout),
        &made,
        &env,
        events,
    )
    .await;
    if let Err(reason) = ready {
        undo(inner, &plan, &made, &env).await;
        return fallback(&plan, reason);
    }
    let isolation = record(inner, (thread, origin), &plan, &made, &env, &start).await?;
    notify(created(&isolation));
    Ok(Some(isolation))
}

async fn record(
    inner: &Inner,
    (thread, origin): (ThreadId, CheckoutId),
    plan: &Plan,
    made: &[NewPiece],
    env: &[(OsString, OsString)],
    start: &Start,
) -> Result<Isolation, RuntimeError> {
    let works_in = plan
        .works_in_root
        .then(|| made.iter().find(|piece| piece.label.is_empty()))
        .flatten()
        .map(|piece| piece.checkout);
    let base = std::fs::canonicalize(&plan.base).unwrap_or_else(|_| plan.base.clone());
    let recorded_pieces = made.to_vec();
    let first_turn = match start {
        Start::FirstTurn(turn) => Some((*turn, inner.owner)),
        _ => None,
    };
    let unarchive = matches!(start, Start::Remount(_));
    let recorded = inner
        .db
        .run(move |db| {
            if let Some(turn) = first_turn {
                return db.record_first_turn_isolation(
                    turn,
                    origin,
                    &base,
                    works_in,
                    &recorded_pieces,
                );
            }
            let record = if unarchive {
                Db::record_remounted_isolation
            } else {
                Db::record_isolation
            };
            record(db, thread, origin, &base, works_in, &recorded_pieces)
        })
        .await;
    if recorded.is_err() {
        undo(inner, plan, made, env).await;
        plan.release();
    }
    recorded
}

/// O aviso de que a thread trabalha na cópia.
fn created(isolation: &Isolation) -> String {
    let mut notice = format!(
        "a thread trabalha no checkout isolado em {}",
        isolation.root.display()
    );
    let branches: Vec<String> = isolation
        .pieces
        .iter()
        .filter_map(|piece| {
            let branch = piece.branch.as_ref()?;
            Some(if piece.label.is_empty() {
                format!("branch {branch}")
            } else {
                format!("{} na branch {branch}", piece.label)
            })
        })
        .collect();
    if !branches.is_empty() {
        let _ = write!(notice, " ({})", branches.join(", "));
    }
    notice.push_str("; a pasta original só muda no merge (`trama thread merge`)");
    notice
}

/// Onde fica a cópia e quais peças ela tem, ou por que a thread fica em `local`.
fn plan(
    db: &Db,
    instance: &Path,
    thread: ThreadId,
    slug: String,
    origin: CheckoutId,
    dir: CheckoutDir,
) -> Result<Result<Plan, String>, DbError> {
    let checkout = db.checkout(origin)?;
    let scope = db.checkout_scope(origin)?;
    let workspace_root = db.workspace_root(checkout.workspace_id)?;
    let own = instance.join(thread.to_string());
    let name = checkout.root.file_name().map_or_else(
        || "checkout".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let is_root = workspace_root.as_deref() == Some(checkout.root.as_path());
    if scope.folders().is_virtual() {
        return checked(db, thread, virtual_plan(&scope, own, slug));
    }
    let inner_repositories: Vec<(PathBuf, PathBuf)> = scope
        .repositories
        .iter()
        .filter(|listed| is_root && listed.dir != checkout.root)
        .filter_map(|listed| {
            let relative = listed.dir.strip_prefix(&checkout.root).ok()?;
            Some((relative.to_path_buf(), listed.dir.clone()))
        })
        .collect();
    let workspace_like = is_root && (!inner_repositories.is_empty() || checkout.vcs != Vcs::Git);
    let place = Place {
        root: &checkout.root,
        workspace_root: workspace_root.as_deref(),
        own: &own,
        name: &name,
        slug: &slug,
        is_root,
        workspace_like,
    };
    let Located {
        base,
        managed,
        reserved,
    } = place.base(dir);
    let mut pieces = vec![Planned {
        label: String::new(),
        origin,
        origin_root: checkout.root.clone(),
        dir: base.clone(),
        git: checkout.vcs == Vcs::Git && inner_repositories.is_empty(),
        source: None,
        kept: None,
    }];
    let roots: Vec<PathBuf> = inner_repositories
        .iter()
        .map(|(_, root)| root.clone())
        .collect();
    let registered = db.checkouts_at(&roots)?;
    for (relative, root) in inner_repositories {
        let Some(&origin) = registered.get(&root) else {
            continue;
        };
        pieces.push(Planned {
            label: relative.to_string_lossy().into_owned(),
            origin,
            origin_root: root,
            dir: base.join(&relative),
            git: true,
            source: None,
            kept: None,
        });
    }
    let plan = Plan {
        base,
        managed,
        works_in_root: true,
        pieces,
        slug,
        reserved,
    };
    let verdict = checked(db, thread, plan.clone())?;
    if verdict.is_err() {
        plan.release();
    }
    Ok(verdict)
}

/// Num workspace virtual, uma cópia por membro, pelo apelido, sempre na instância (K38).
fn virtual_plan(scope: &trama_db::ThreadScope, own: PathBuf, slug: String) -> Plan {
    let pieces = scope
        .members
        .iter()
        .map(|member| Planned {
            label: member.alias.clone(),
            origin: member.checkout,
            origin_root: member.root.clone(),
            dir: own.join(&member.alias),
            git: member.vcs == Vcs::Git,
            source: None,
            kept: None,
        })
        .collect();
    Plan {
        base: own,
        managed: None,
        works_in_root: false,
        pieces,
        slug,
        reserved: None,
    }
}

/// O que decide a pasta da cópia de um checkout.
struct Place<'a> {
    root: &'a Path,
    workspace_root: Option<&'a Path>,
    /// A pasta da thread na instância.
    own: &'a Path,
    name: &'a str,
    slug: &'a str,
    is_root: bool,
    /// Se o checkout é a raiz de um workspace com repositórios internos ou sem git.
    workspace_like: bool,
}

impl Place<'_> {
    /// Onde fica a cópia: a pasta da peça da raiz e, ao lado de um workspace, a pasta oculta
    /// `.trama-wt` dele (K10). Ao lado, a pasta do nome curto ganha um sufixo quando outra thread
    /// já usa o mesmo nome, e fica reservada.
    fn base(&self, dir: CheckoutDir) -> Located {
        let instance = || Located {
            base: self.own.join(self.name),
            managed: None,
            reserved: None,
        };
        let beside = |slug_dir: PathBuf, relative: &Path, managed: Option<PathBuf>| {
            let reserved = unique(slug_dir.clone());
            Located {
                base: reserved.clone().unwrap_or(slug_dir).join(relative),
                managed,
                reserved,
            }
        };
        match dir {
            CheckoutDir::Instance => instance(),
            CheckoutDir::Beside if self.workspace_like => {
                let managed = self.root.join(BESIDE_DIR);
                beside(managed.join(self.slug), Path::new(""), Some(managed))
            }
            CheckoutDir::Beside if self.is_root => {
                self.root.parent().map_or_else(instance, |parent| {
                    let next_to = parent.join(format!("{}-wt", self.name));
                    beside(next_to.join(self.slug), Path::new(""), None)
                })
            }
            CheckoutDir::Beside => self
                .workspace_root
                .and_then(|root| Some((root, self.root.strip_prefix(root).ok()?)))
                .map_or_else(instance, |(root, relative)| {
                    let managed = root.join(BESIDE_DIR);
                    beside(managed.join(self.slug), relative, Some(managed))
                }),
        }
    }
}

/// Onde a cópia fica, como [`Place::base`] decide.
struct Located {
    base: PathBuf,
    managed: Option<PathBuf>,
    reserved: Option<PathBuf>,
}

/// A cópia, se a pasta dela não cai dentro de outro checkout cadastrado (K10), menos a pasta
/// oculta do próprio workspace.
fn checked(db: &Db, thread: ThreadId, plan: Plan) -> Result<Result<Plan, String>, DbError> {
    let inside_managed = plan
        .managed
        .as_ref()
        .is_some_and(|managed| plan.base.starts_with(managed));
    if !inside_managed {
        // A Git tree kept for recorded versions can still own this checkout after archive.
        let archived = db.isolation(thread)?.filter(|copy| !copy.is_live());
        let remount = archived.as_ref().map(|copy| copy.root.as_path());
        if let Some(root) = db.enclosing_checkout(&plan.base, remount)? {
            return Ok(Err(format!(
                "a pasta {} cairia dentro do checkout em {}",
                plan.base.display(),
                root.display()
            )));
        }
    }
    Ok(Ok(plan))
}

/// A pasta, ou a primeira com sufixo numérico que ainda não existe, já criada vazia: criar a pasta
/// é o que a reserva, e outra thread com o mesmo nome curto fica com a seguinte. Sem conseguir
/// criar nenhuma, devolve `None`, e a criação da cópia falha na pasta pedida, com o motivo.
fn unique(base: PathBuf) -> Option<PathBuf> {
    let name = base
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if let Some(parent) = base.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    (1..=NAME_ATTEMPTS)
        .map(|index| {
            if index == 1 {
                base.clone()
            } else {
                base.with_file_name(format!("{name}-{index}"))
            }
        })
        .find_map(|candidate| match std::fs::create_dir(&candidate) {
            Ok(()) => Some(Some(candidate)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => None,
            Err(_) => Some(None),
        })
        .flatten()
}

/// Os GiB livres no volume onde a cópia vai ficar, pelo amostrador da máquina.
async fn free_disk(inner: &Inner, base: &Path) -> Option<f64> {
    let sampler = Arc::clone(&inner.machine.sampler);
    let folder = existing_ancestor(base);
    tokio::task::spawn_blocking(move || {
        sampler
            .sample(&[MachineResource::Disk], &[folder])
            .disk_free_gib
    })
    .await
    .ok()
    .flatten()
}

/// Cria as peças: as linhas do tempo primeiro, a da raiz antes de tudo, e depois os worktrees,
/// que ficam dentro dela num workspace. Uma falha desfaz o que já foi criado.
async fn build(
    inner: &Arc<Inner>,
    plan: &Plan,
    settings: &IsolationSettings,
    env: &[(OsString, OsString)],
    notify: &(impl Fn(String) + Sync),
) -> Result<Vec<NewPiece>, String> {
    let mut made = Vec::new();
    let mut ordered: Vec<&Planned> = plan.pieces.iter().filter(|piece| !piece.git).collect();
    ordered.extend(plan.pieces.iter().filter(|piece| piece.git));
    for piece in ordered {
        let result = if piece.git {
            worktree(inner, plan, piece, settings, env, notify).await
        } else {
            timeline(inner, plan, piece).await
        };
        match result {
            Ok(new) => made.push(new),
            Err(reason) => {
                undo(inner, plan, &made, env).await;
                return Err(reason);
            }
        }
    }
    Ok(made)
}

/// A peça sem git: a linha do tempo da origem, depois de um sync, num fork montado na pasta.
async fn timeline(inner: &Inner, plan: &Plan, piece: &Planned) -> Result<NewPiece, String> {
    let (origin, dir, managed) = (piece.origin, piece.dir.clone(), plan.managed.clone());
    // A fork's piece forks the timeline its parent has mounted, with the parent's edits.
    let copied = piece
        .source
        .as_ref()
        .map_or(origin, |source| source.checkout);
    let label = piece.label.clone();
    let kept = match piece.kept {
        Some(Kept::Timeline(timeline)) => Some(timeline),
        _ => None,
    };
    inner
        .db
        .run(move |db| {
            let fork = timeline_to_mount(db, copied, kept)?;
            let mounted = match &managed {
                Some(managed) => db.mount_isolated(fork, &dir, managed),
                None => db.mount_timeline(fork, &dir),
            };
            let checkout = match mounted {
                Ok(checkout) => checkout,
                Err(error) => {
                    if kept != Some(fork) {
                        db.archive_timeline(fork)?;
                    }
                    return Err(error);
                }
            };
            Ok(NewPiece {
                label,
                origin,
                checkout: checkout.id,
                root: checkout.root,
                kind: IsolationKind::Timeline,
                branch: None,
                timeline: Some(fork),
            })
        })
        .await
        .map_err(|error| error.to_string())
}

/// Reuses the timeline that kept the edits, or forks a new one after the old one was released.
fn timeline_to_mount(
    db: &mut Db,
    copied: CheckoutId,
    kept: Option<TimelineId>,
) -> Result<TimelineId, DbError> {
    match kept.map(|timeline| db.timeline(timeline)).transpose() {
        Ok(Some(timeline)) if !timeline.archived => return Ok(timeline.id),
        Ok(_) | Err(DbError::NotFound { .. }) => {}
        Err(error) => return Err(error),
    }
    db.sync_only(copied)?;
    let mounted = db.mounted_timeline(copied)?.ok_or(DbError::NotFound {
        entity: "linha do tempo montada",
        id: copied.to_string(),
    })?;
    Ok(db.fork_timeline(mounted.id)?.id)
}

/// A peça com git: um worktree numa branch nova, no commit atual da origem ou no da
/// `git.starting_branch`, registrado como checkout do mesmo workspace.
async fn worktree(
    inner: &Inner,
    plan: &Plan,
    piece: &Planned,
    settings: &IsolationSettings,
    env: &[(OsString, OsString)],
    notify: &(impl Fn(String) + Sync),
) -> Result<NewPiece, String> {
    let key = super::PieceLabel::of(&piece.label).to_string();
    let start = settings
        .starting
        .get(&key)
        .cloned()
        .unwrap_or_else(|| "HEAD".to_owned());
    let (env, origin_root, dir) = (env.to_vec(), piece.origin_root.clone(), piece.dir.clone());
    let source = piece.source.as_ref().map(|source| source.root.clone());
    let wanted = format!("trama/{}", plan.slug);
    let reattached = reattach(&env, piece).await?;
    let reused = reattached.is_some();
    let (branch, left) = match reattached {
        Some(branch) => (branch, Vec::new()),
        None => new_worktree(env, (origin_root, dir), source, wanted, start).await?,
    };
    if !left.is_empty() {
        notify(left_behind(&piece.origin_root, &left));
    }
    let (dir, label, origin) = (piece.dir.clone(), piece.label.clone(), piece.origin);
    let branch_name = branch.clone();
    let opened = inner
        .db
        .run(move |db| db.open_workspace(&dir).map(|opened| opened.checkout))
        .await;
    match opened {
        Ok(checkout) => Ok(NewPiece {
            label,
            origin,
            checkout: checkout.id,
            root: checkout.root,
            kind: IsolationKind::Git,
            branch: Some(branch_name),
            timeline: None,
        }),
        Err(error) => {
            let env = git::environment(inner.home.as_deref());
            let _ = git::remove_worktree(&env, &piece.origin_root, &piece.dir);
            if !reused {
                git::delete_branch(&env, &piece.origin_root, &branch, true);
            }
            Err(error.to_string())
        }
    }
}

/// Puts the worktree of the piece back on the branch that kept its work when the thread's copy
/// was archived (K13, L53). `None` when the piece kept no branch or the branch is gone, as after
/// a merge.
async fn reattach(env: &[(OsString, OsString)], piece: &Planned) -> Result<Option<String>, String> {
    let Some(Kept::Branch(branch)) = piece.kept.clone() else {
        return Ok(None);
    };
    let (env, origin, dir) = (env.to_vec(), piece.origin_root.clone(), piece.dir.clone());
    tokio::task::spawn_blocking(move || {
        if !git::branch_exists(&env, &origin, &branch) {
            return Ok(None);
        }
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        git::attach_worktree(&env, &origin, &branch, &dir).map(|()| Some(branch))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Creates the worktree of the piece in `dir` on a new branch, at `start` or where the fork's
/// parent is (`source`), and gives the branch and the uncommitted paths of the origin that stayed
/// behind.
async fn new_worktree(
    env: Vec<(OsString, OsString)>,
    (origin_root, dir): (PathBuf, PathBuf),
    source: Option<PathBuf>,
    wanted: String,
    start: String,
) -> Result<(String, Vec<String>), String> {
    tokio::task::spawn_blocking(move || {
        // A fork starts where its parent is, and takes what the parent has not committed (L43).
        let (start, left) = match &source {
            Some(source) => (git::head(&env, source)?, Vec::new()),
            None => (
                start,
                git::uncommitted(&env, &origin_root).unwrap_or_default(),
            ),
        };
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let branch = new_branch(&wanted, |branch| {
            git::add_worktree(&env, &origin_root, branch, &dir, &start).map_err(|reason| {
                // Outra thread pode criar a mesma branch entre a escolha do nome e o `worktree add`:
                // o git recusa, e o nome seguinte é tentado.
                let taken = git::branch_exists(&env, &origin_root, branch);
                (reason, taken)
            })
        })?;
        if let Some(source) = &source
            && let Err(reason) = git::carry_uncommitted(&env, source, &dir, &start)
        {
            let _ = git::remove_worktree(&env, &origin_root, &dir);
            git::delete_branch(&env, &origin_root, &branch, true);
            return Err(format!(
                "the uncommitted changes of {} did not reach the copy: {reason}",
                source.display()
            ));
        }
        Ok::<_, String>((branch, left))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Quantos nomes, com o sufixo numérico, a criação tenta antes de desistir.
const NAME_ATTEMPTS: usize = 100;

/// Cria a branch `wanted`, ou a primeira com sufixo numérico que o git aceita: `create` devolve,
/// na falha, o motivo e se a falha foi o nome já existir.
fn new_branch(
    wanted: &str,
    mut create: impl FnMut(&str) -> Result<(), (String, bool)>,
) -> Result<String, String> {
    let mut last = String::new();
    for index in 1..=NAME_ATTEMPTS {
        let branch = if index == 1 {
            wanted.to_owned()
        } else {
            format!("{wanted}-{index}")
        };
        match create(&branch) {
            Ok(()) => return Ok(branch),
            Err((reason, true)) => last = reason,
            Err((reason, false)) => return Err(reason),
        }
    }
    Err(last)
}

/// O aviso das mudanças não commitadas que ficaram na pasta original (K16).
fn left_behind(origin: &Path, paths: &[String]) -> String {
    const SHOWN: usize = 5;
    let listed: Vec<&str> = paths.iter().take(SHOWN).map(String::as_str).collect();
    let more = paths.len().saturating_sub(SHOWN);
    let mut text = listed.join(", ");
    if more > 0 {
        let _ = write!(text, " e mais {more}");
    }
    format!(
        "as mudanças não commitadas de {} não foram para o checkout isolado: {text}",
        origin.display()
    )
}

/// Roda o prepare e o `WorktreeCreate` de cada peça. O prepare que falha só avisa; o hook que
/// recusa desfaz a cópia (qualquer código diferente de 0 falha a criação).
async fn prepare_all(
    inner: &Arc<Inner>,
    thread: ThreadId,
    (plan, timeout): (&Plan, Duration),
    made: &[NewPiece],
    env: &[(OsString, OsString)],
    events: &mpsc::UnboundedSender<TurnEvent>,
) -> Result<(), String> {
    for piece in made {
        if let Some(reason) = prepare(&piece.root, env, timeout).await {
            let _ = events.send(TurnEvent::IsolationNotice {
                notice: format!(
                    "o prepare do checkout isolado falhou em {}: {reason}",
                    piece.root.display()
                ),
            });
        }
    }
    let settings_root = workspace_root(inner, made).await;
    let hooks = crate::turn_end::thread_hooks(
        inner,
        thread,
        (plan.base.clone(), settings_root.as_deref()),
        events.clone(),
    )
    .await
    .map_err(|error| error.to_string())?;
    let Some(hooks) = hooks.hooks else {
        return Ok(());
    };
    for piece in made {
        let mut fields = Map::new();
        let name = piece.branch.clone().unwrap_or_else(|| plan.slug.clone());
        fields.insert("name".to_owned(), name.into());
        fields.insert(
            "worktree_path".to_owned(),
            piece.root.display().to_string().into(),
        );
        let firing = Firing {
            event: HookEvent::WorktreeCreate,
            subject: None,
            aliases: Vec::new(),
            fields,
        };
        let outcome = hooks.fire(&firing, &CancellationToken::new()).await;
        if let Some(refusal) = outcome.refusal {
            return Err(format!(
                "um hook WorktreeCreate recusou: {}",
                refusal.reason
            ));
        }
    }
    Ok(())
}

/// A raiz do workspace da cópia, de onde vêm as settings.
async fn workspace_root(inner: &Inner, made: &[NewPiece]) -> Option<PathBuf> {
    let checkout = made.first()?.checkout;
    inner
        .db
        .run(move |db| {
            let checkout = db.checkout(checkout)?;
            db.workspace_root(checkout.workspace_id)
        })
        .await
        .ok()
        .flatten()
}

/// Roda o primeiro prepare script que a peça tem, na pasta dela, num grupo de processos próprio;
/// devolve por que falhou. Passado o `timeout` (`workspace.prepare_timeout_secs`), o grupo inteiro
/// é morto, com o que o prepare deixou rodando, e o motivo diz isso.
async fn prepare(dir: &Path, env: &[(OsString, OsString)], timeout: Duration) -> Option<String> {
    let script = PREPARE
        .iter()
        .map(|relative| dir.join(relative))
        .find(|path| std::fs::symlink_metadata(path).is_ok())?;
    let child = tokio::process::Command::new(&script)
        .current_dir(dir)
        .env_clear()
        .envs(env.iter().map(|(name, value)| (name, value)))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .spawn();
    let child = match child {
        Ok(child) => child,
        Err(error) => return Some(error.to_string()),
    };
    let group = child
        .id()
        .and_then(|id| rustix::process::Pid::from_raw(i32::try_from(id).ok()?));
    match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Err(_) => {
            // Um neto que o prepare deixou para trás segura o stderr e o disco: sai junto.
            if let Some(group) = group {
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            }
            Some(format!(
                "passou de {} s e foi interrompido (`{PREPARE_TIMEOUT}`)",
                timeout.as_secs()
            ))
        }
        Ok(Ok(output)) if output.status.success() => None,
        Ok(Ok(output)) => {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            Some(if stderr.is_empty() {
                format!("saiu com {}", output.status)
            } else {
                stderr
            })
        }
        Ok(Err(error)) => Some(error.to_string()),
    }
}

/// Desfaz as peças criadas: os worktrees e as branches, as montagens e as pastas.
async fn undo(inner: &Inner, plan: &Plan, made: &[NewPiece], env: &[(OsString, OsString)]) {
    let checkouts: Vec<CheckoutId> = made.iter().map(|piece| piece.checkout).collect();
    // What kept the work of an archived copy stays, so the work is not lost (K13).
    let forks: Vec<_> = made
        .iter()
        .filter_map(|piece| piece.timeline)
        .filter(|timeline| {
            !plan
                .pieces
                .iter()
                .any(|planned| planned.kept == Some(Kept::Timeline(*timeline)))
        })
        .collect();
    let dropped = inner
        .db
        .run(move |db| {
            db.drop_checkouts(&checkouts)?;
            for fork in forks {
                db.archive_timeline(fork)?;
            }
            Ok(())
        })
        .await;
    if let Err(error) = dropped {
        tracing::warn!(%error, "an unfinished isolated checkout stayed in the database");
    }
    let origins: Vec<(PathBuf, PathBuf, Option<String>)> =
        made.iter()
            .filter(|piece| piece.kind == IsolationKind::Git)
            .filter_map(|piece| {
                let planned = plan
                    .pieces
                    .iter()
                    .find(|planned| planned.label == piece.label)?;
                let branch = piece.branch.clone().filter(|branch| {
                    plan.kept(&piece.label) != Some(&Kept::Branch(branch.clone()))
                });
                Some((planned.origin_root.clone(), piece.root.clone(), branch))
            })
            .collect();
    let (env, base) = (env.to_vec(), plan.base.clone());
    let _ = tokio::task::spawn_blocking(move || {
        for (origin, dir, branch) in origins.iter().rev() {
            let _ = git::remove_worktree(&env, origin, dir);
            if let Some(branch) = branch {
                git::delete_branch(&env, origin, branch, true);
            }
        }
        let _ = std::fs::remove_dir_all(&base);
    })
    .await;
}

#[cfg(test)]
#[path = "create_tests.rs"]
mod tests;
