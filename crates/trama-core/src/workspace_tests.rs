// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use super::*;

fn checkout(root: &str) -> Checkout {
    Checkout {
        id: CheckoutId::new(),
        workspace_id: WorkspaceId::new(),
        root: PathBuf::from(root),
        vcs: Vcs::None,
        git_common_dir: None,
        repository_id: None,
        identity: Identity::Marker,
        created_at: Timestamp::from_millis(0),
        last_opened_at: Timestamp::from_millis(0),
    }
}

#[test]
fn paths_are_kept_relative_to_the_checkout_root() {
    let checkout = checkout("/home/pessoa/projeto");
    let relative = checkout
        .relativize(Path::new("/home/pessoa/projeto/src/main.rs"))
        .unwrap();
    assert_eq!(relative, PathBuf::from("src/main.rs"));
}

#[test]
fn a_relative_path_follows_the_checkout_when_it_moves() {
    let mut checkout = checkout("/home/pessoa/projeto");
    let relative = checkout
        .relativize(Path::new("/home/pessoa/projeto/README.md"))
        .unwrap();
    checkout.root = PathBuf::from("/srv/projeto");
    assert_eq!(
        checkout.resolve(&relative),
        PathBuf::from("/srv/projeto/README.md")
    );
}

#[test]
fn vcs_and_identity_read_back_from_their_stored_names() {
    let stored: Vec<_> = Vcs::ALL.into_iter().map(Vcs::as_str).collect();
    assert_eq!(stored, ["none", "git"]);
    let stored: Vec<_> = Identity::ALL.into_iter().map(Identity::as_str).collect();
    assert_eq!(stored, ["marker", "path"]);
    for vcs in Vcs::ALL {
        assert_eq!(vcs.as_str().parse::<Vcs>(), Ok(vcs));
    }
    for identity in Identity::ALL {
        assert_eq!(identity.as_str().parse::<Identity>(), Ok(identity));
    }
    assert!("svn".parse::<Vcs>().is_err());
    assert!("inode".parse::<Identity>().is_err());
}

#[test]
fn a_path_outside_the_checkout_is_refused() {
    let checkout = checkout("/home/pessoa/projeto");
    let error = checkout.relativize(Path::new("/etc/hosts")).unwrap_err();
    assert_eq!(error.root, PathBuf::from("/home/pessoa/projeto"));
}
