// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use super::*;

#[test]
fn file_kinds_read_back_from_their_stored_names() {
    let stored: Vec<_> = FileKind::ALL.into_iter().map(FileKind::as_str).collect();
    assert_eq!(stored, ["text", "binary", "link"]);
    for kind in FileKind::ALL {
        assert_eq!(kind.as_str().parse::<FileKind>(), Ok(kind));
    }
    assert!("directory".parse::<FileKind>().is_err());
}
