// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

use super::*;

// Um nome fora de UTF-8 só existe num disco que o aceita, como os do Linux; o APFS o recusa, e o
// teste fica no caminho, sem passar pelo disco.
#[test]
fn a_path_that_is_not_utf8_is_a_typed_error() {
    let root = Path::new("/checkout");
    let path = root.join("src").join(OsStr::from_bytes(b"\xff.txt"));

    let error = relative(root, &path).unwrap_err();

    assert!(
        matches!(&error, SyncError::NonUtf8Path { path: found } if *found == path),
        "{error:?}"
    );
}
