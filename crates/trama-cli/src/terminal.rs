//! As teclas do terminal do stdin enquanto o agente espera uma resposta (H23).
//!
//! Enquanto a pergunta existe, o terminal fica sem modo canônico, sem eco e sem sinais: cada tecla
//! chega na hora, inclusive o Esc e o Ctrl-D, e o que a pessoa digita é mostrado pela pergunta. O
//! modo do terminal volta ao original quando a pergunta termina.

use std::io::{self, IsTerminal};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::termios::{self, LocalModes, OptionalActions, SpecialCodeIndex, Termios};

use crate::keys::{Decoder, Key};
use crate::questions::Keyboard;

/// De quanto em quanto tempo a leitura confere se a pergunta ainda vale.
const CHECK: Timespec = Timespec {
    tv_sec: 0,
    tv_nsec: 50_000_000,
};

/// Se o stdin é um terminal em que a pessoa pode responder.
pub fn interactive() -> bool {
    io::stdin().is_terminal()
}

/// As teclas do stdin, enquanto `valid` diz que a pergunta vale.
pub struct Terminal<F> {
    original: Termios,
    decoder: Decoder,
    pending: std::collections::VecDeque<Key>,
    valid: F,
}

impl<F: FnMut() -> bool> Terminal<F> {
    /// Tira o terminal do modo canônico até o valor sair de cena.
    pub fn open(valid: F) -> io::Result<Self> {
        let original = termios::tcgetattr(io::stdin())?;
        let mut keys = original.clone();
        keys.local_modes
            .remove(LocalModes::ICANON | LocalModes::ECHO | LocalModes::ISIG);
        keys.special_codes[SpecialCodeIndex::VMIN] = 1;
        keys.special_codes[SpecialCodeIndex::VTIME] = 0;
        termios::tcsetattr(io::stdin(), OptionalActions::Now, &keys)?;
        Ok(Self {
            original,
            decoder: Decoder::default(),
            pending: std::collections::VecDeque::new(),
            valid,
        })
    }

    /// O que chegou ao terminal desde a última leitura, se chegou algo. O fim da entrada, ou um
    /// erro de leitura, é o Ctrl-D.
    fn read(&mut self) -> Vec<Key> {
        let stdin = io::stdin();
        let mut ready = [PollFd::new(&stdin, PollFlags::IN)];
        match poll(&mut ready, Some(&CHECK)) {
            Ok(0) | Err(rustix::io::Errno::INTR) => return Vec::new(),
            Ok(_) => {}
            Err(_) => return vec![Key::End],
        }
        let mut chunk = [0; 64];
        match rustix::io::read(&stdin, &mut chunk) {
            Ok(0) | Err(_) => vec![Key::End],
            Ok(read) => self.decoder.keys(&chunk[..read]),
        }
    }
}

impl<F: FnMut() -> bool> Keyboard for Terminal<F> {
    fn key(&mut self) -> Option<Key> {
        loop {
            if !(self.valid)() {
                return None;
            }
            if let Some(key) = self.pending.pop_front() {
                return Some(key);
            }
            let keys = self.read();
            self.pending.extend(keys);
        }
    }
}

impl<F> Drop for Terminal<F> {
    fn drop(&mut self) {
        let _ = termios::tcsetattr(io::stdin(), OptionalActions::Now, &self.original);
    }
}

/// Manda ao próprio processo o Ctrl-C que a pergunta recebeu, para ele ter o efeito de sempre.
pub fn interrupt() {
    let _ = rustix::process::kill_process(rustix::process::getpid(), rustix::process::Signal::INT);
}
