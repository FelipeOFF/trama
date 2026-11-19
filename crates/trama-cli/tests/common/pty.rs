//! Um pseudo-terminal para o stdin do `trama`: o lado do teste digita as teclas, e o processo lê
//! do terminal como de um TTY de verdade.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::process::Stdio;

use rustix::pty::{self, OpenptFlags};
use rustix::termios::{self, LocalModes};

pub struct Pty {
    master: File,
    terminal: File,
}

impl Pty {
    pub fn open() -> Self {
        let master = pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        pty::grantpt(&master).unwrap();
        pty::unlockpt(&master).unwrap();
        let terminal = pty::ptsname(&master, Vec::new()).unwrap();
        Self {
            master: File::from(master),
            terminal: OpenOptions::new()
                .read(true)
                .write(true)
                .open(PathBuf::from(terminal.into_string().unwrap()))
                .unwrap(),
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

    /// Se o terminal está no modo de sempre: canônico, com eco e com os sinais do teclado.
    pub fn is_canonical(&self) -> bool {
        termios::tcgetattr(&self.terminal)
            .unwrap()
            .local_modes
            .contains(LocalModes::ICANON | LocalModes::ECHO | LocalModes::ISIG)
    }
}
