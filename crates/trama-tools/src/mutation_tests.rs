// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io;
use std::path::Path;
use std::sync::mpsc;
use std::thread;

use trama_core::Redactions;

use super::run;
use crate::{CancellationToken, Context, INTERRUPTED, Output, path};

fn context(root: &Path) -> Context {
    Context {
        workspace_root: root.to_path_buf(),
        root: root.to_path_buf(),
        members: Vec::new(),
        attached: Vec::new(),
        start: None,
        redactions: Redactions::new(),
        cancel: CancellationToken::new(),
    }
}

#[test]
fn overlapping_checkouts_share_the_reservation_until_their_read_and_write_finish() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let checkout = root.join("api");
    std::fs::create_dir(&checkout).unwrap();
    let file = checkout.join("counter.txt");
    std::fs::write(&file, "a").unwrap();
    let mut nested = context(&root);
    nested.root = checkout;
    let (entered, waiting) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let first = thread::spawn(move || {
        run(&nested, move |context| {
            let path = context.root.join("counter.txt");
            let text = std::fs::read_to_string(&path).unwrap();
            entered.send(()).unwrap();
            // Fechado o canal, mesmo por uma asserção que falhou, a escrita segue.
            let _ = released.recv();
            std::fs::write(path, text + "b").unwrap();
            Ok(Output::ok("first"))
        })
    });
    waiting.recv().unwrap();
    let competing = path::resolve(&root, ".").unwrap();
    assert_eq!(
        competing.try_lock().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );

    let workspace = context(&root);
    let second = thread::spawn(move || {
        run(&workspace, move |context| {
            let path = context.root.join("api/counter.txt");
            let text = std::fs::read_to_string(&path).unwrap();
            std::fs::write(path, text + "c").unwrap();
            Ok(Output::ok("second"))
        })
    });
    drop(release);
    assert_eq!(first.join().unwrap(), Output::ok("first"));
    assert_eq!(second.join().unwrap(), Output::ok("second"));
    assert_eq!(std::fs::read_to_string(file).unwrap(), "abc");
    competing.try_lock().unwrap();
}

#[test]
fn a_call_cancelled_before_the_reservation_does_not_run() {
    let dir = tempfile::tempdir().unwrap();
    let context = context(dir.path());
    context.cancel.cancel();

    let output = run(&context, |_| {
        unreachable!("the work ran after the cancellation")
    });

    assert_eq!(output, Output::error(INTERRUPTED));
}

#[test]
fn a_missing_checkout_refuses_the_call_without_running_it() {
    let dir = tempfile::tempdir().unwrap();
    let context = context(&dir.path().join("missing"));

    let output = run(&context, |_| {
        unreachable!("the work ran without the reservation")
    });

    assert!(output.is_error, "{output:?}");
    assert!(
        output
            .content
            .starts_with("The checkout root cannot be read"),
        "{output:?}"
    );
}
