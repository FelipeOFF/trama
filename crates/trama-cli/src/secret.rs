//! A leitura de um segredo, como uma chave de API: num terminal, sem eco; num pipe, a primeira
//! linha do stdin.

use std::io::{self, BufRead, IsTerminal, Write};

use rustix::termios::{self, LocalModes, OptionalActions, Termios};
use tokio::sync::oneshot;

/// Lê o segredo e devolve a linha sem a quebra do fim, ou `None` se a pessoa apertou Ctrl-C.
///
/// Num terminal, o rótulo vai para o stderr depois de o eco ser desligado, e o eco volta antes
/// de voltar daqui, também no Ctrl-C.
pub async fn read(label: &str) -> io::Result<Option<String>> {
    if !io::stdin().is_terminal() {
        return line().map(Some);
    }
    let quiet = Quiet::start()?;
    let mut err = io::stderr();
    let _ = write!(err, "{label}: ");
    let _ = err.flush();
    let (sender, typed) = oneshot::channel();
    // A leitura bloqueia numa thread solta: no Ctrl-C, o processo sai sem esperá-la.
    std::thread::spawn(move || {
        let _ = sender.send(line());
    });
    let typed = tokio::select! {
        typed = typed => Some(typed.map_err(|_| io::Error::other("a leitura do terminal parou"))??),
        _ = tokio::signal::ctrl_c() => None,
    };
    drop(quiet);
    let _ = writeln!(err);
    Ok(typed)
}

/// A primeira linha do stdin, sem a quebra do fim.
fn line() -> io::Result<String> {
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim_end_matches(['\r', '\n']).to_owned())
}

/// O terminal do stdin sem eco enquanto o valor existe.
struct Quiet {
    original: Termios,
}

impl Quiet {
    fn start() -> io::Result<Self> {
        let original = termios::tcgetattr(io::stdin())?;
        let mut quiet = original.clone();
        quiet.local_modes.remove(LocalModes::ECHO);
        termios::tcsetattr(io::stdin(), OptionalActions::Now, &quiet)?;
        Ok(Self { original })
    }
}

impl Drop for Quiet {
    fn drop(&mut self) {
        let _ = termios::tcsetattr(io::stdin(), OptionalActions::Now, &self.original);
    }
}
