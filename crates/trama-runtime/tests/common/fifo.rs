//! Um FIFO temporário que libera leitores bloqueados quando o teste termina ou falha.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::io::Write;
use std::path::PathBuf;

pub struct Fifo(PathBuf);

impl Fifo {
    pub fn new(path: PathBuf) -> Self {
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        Self(path)
    }
}

impl Drop for Fifo {
    fn drop(&mut self) {
        let mut pipe = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.0)
            .unwrap();
        pipe.write_all(b"released\n").unwrap();
    }
}
