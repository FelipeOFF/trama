#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::sync::{Arc, mpsc};

use tokio::sync::oneshot;
use trama_core::{Redactions, SystemClock};

use super::*;

async fn setup() -> (tempfile::TempDir, Bridge, ThreadId, SessionBinding) {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let db = Bridge::open(
        dir.path().join("trama.db"),
        Arc::new(SystemClock),
        Redactions::new(),
    )
    .await
    .unwrap();
    let binding = SessionBinding {
        session_id: "sess-1".into(),
        cwd: project.clone(),
        cursor: None,
    };
    let session = binding.clone();
    let thread = db
        .run(move |db| {
            let opened = db.open_workspace(&project)?;
            let thread = db.create_thread(opened.checkout.id, Some("Atual"))?;
            db.bind_session(thread.id, &session, thread.mutation_version)?;
            Ok(thread.id)
        })
        .await
        .unwrap();
    (dir, db, thread, binding)
}

async fn block_database(db: &Bridge) -> (mpsc::Sender<()>, JoinHandle<()>) {
    let db = db.clone();
    let (started, ready) = oneshot::channel();
    let (release, blocked) = mpsc::channel();
    let task = tokio::spawn(async move {
        db.run(move |_| {
            started.send(()).unwrap();
            blocked.recv().unwrap();
            Ok(())
        })
        .await
        .unwrap();
    });
    ready.await.unwrap();
    (release, task)
}

#[tokio::test]
async fn dropping_a_monitor_invalidates_its_title_write_already_queued_in_the_database() {
    let (_dir, db, thread, binding) = setup().await;
    let (_sender, titles) = watch::channel(Patch::Set("Antigo".to_owned()));
    let cancel = CancellationToken::new();
    let monitor = TitleTask {
        task: tokio::spawn(std::future::pending()),
        cancel: cancel.clone(),
    };
    let (release, blocked) = block_database(&db).await;
    let events = InstanceEvents::default();
    let save = persist(&db, &events, thread, &binding, &titles, cancel);
    tokio::pin!(save);
    assert!(futures_util::poll!(save.as_mut()).is_pending());
    drop(monitor);
    release.send(()).unwrap();
    blocked.await.unwrap();
    save.await.unwrap();

    let stored = db.run(move |db| db.thread(thread)).await.unwrap();
    assert_eq!(stored.title.as_deref(), Some("Atual"));
    assert_eq!(stored.mutation_version.get(), 1);
}

#[tokio::test]
async fn a_queued_write_reads_the_latest_title_and_ignores_a_replaced_binding() {
    let (_dir, db, thread, binding) = setup().await;
    let (sender, titles) = watch::channel(Patch::Set("Antigo".to_owned()));
    let (release, blocked) = block_database(&db).await;
    let events = InstanceEvents::default();
    let mut subscriber = events.subscribe();
    let save = persist(
        &db,
        &events,
        thread,
        &binding,
        &titles,
        CancellationToken::new(),
    );
    tokio::pin!(save);
    assert!(futures_util::poll!(save.as_mut()).is_pending());
    sender.send_replace(Patch::Set("Mais recente".to_owned()));
    release.send(()).unwrap();
    blocked.await.unwrap();
    save.await.unwrap();
    let stored = db.run(move |db| db.thread(thread)).await.unwrap();
    assert_eq!(stored.title.as_deref(), Some("Mais recente"));
    assert_eq!(
        subscriber.try_recv().unwrap(),
        InstanceEvent::ThreadChanged { thread }
    );

    let changed = SessionBinding {
        session_id: "sess-2".into(),
        ..binding.clone()
    };
    db.write(thread, move |db, version| {
        db.bind_session(thread, &changed, version)
    })
    .await
    .unwrap();
    sender.send_replace(Patch::Set("Da sessão antiga".to_owned()));
    persist(
        &db,
        &events,
        thread,
        &binding,
        &titles,
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(
        db.run(move |db| db.thread(thread)).await.unwrap().title,
        stored.title
    );
}
