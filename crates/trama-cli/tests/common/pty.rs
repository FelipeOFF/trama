//! Um pseudo-terminal para o stdin do `trama`: o lado do teste digita as teclas, e o processo lê
//! do terminal como de um TTY de verdade.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::process::Stdio;

use rustix::pty::{self, OpenptFlags};
use rustix::termios::{self, LocalModes, SpecialCodeIndex, Termios};

pub struct Pty {
    master: File,
    terminal: File,
    original: Termios,
}

impl Pty {
    pub fn open() -> Self {
        let master = pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        pty::grantpt(&master).unwrap();
        pty::unlockpt(&master).unwrap();
        let terminal = pty::ptsname(&master, Vec::new()).unwrap();
        let terminal = OpenOptions::new()
            .read(true)
            .write(true)
            .open(PathBuf::from(terminal.into_string().unwrap()))
            .unwrap();
        let original = termios::tcgetattr(&terminal).unwrap();
        Self {
            master: File::from(master),
            terminal,
            original,
        }
    }

    /// O stdin de um processo neste terminal.
    pub fn stdin(&self) -> Stdio {
        Stdio::from(self.terminal.try_clone().unwrap())
    }

    /// Digita as teclas no terminal, de uma vez.
    pub fn type_keys(&self, keys: &[u8]) {
        (&self.master).write_all(keys).unwrap();
    }

    /// Se o modo e os parâmetros de leitura voltaram aos de antes da pergunta.
    pub fn is_restored(&self) -> bool {
        let current = termios::tcgetattr(&self.terminal).unwrap();
        // O kernel do macOS marca PENDIN ao restaurar o modo canônico.
        (current.local_modes & !LocalModes::PENDIN)
            == (self.original.local_modes & !LocalModes::PENDIN)
            && current.special_codes[SpecialCodeIndex::VMIN]
                == self.original.special_codes[SpecialCodeIndex::VMIN]
            && current.special_codes[SpecialCodeIndex::VTIME]
                == self.original.special_codes[SpecialCodeIndex::VTIME]
    }
}
