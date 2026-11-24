//! A saída dos comandos do checkout isolado.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::size;

#[test]
fn the_size_shows_the_largest_unit_under_1024() {
    assert_eq!(size(512), "512 B");
    assert_eq!(size(1536), "1.5 KiB");
    assert_eq!(size(3 * 1024 * 1024), "3.0 MiB");
    assert_eq!(size(5 * 1024 * 1024 * 1024), "5.0 GiB");
}
