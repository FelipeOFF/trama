//! A leitura e a gravação de uma edição usam a mesma reserva do workspace. Assim duas tools
//! não preparam versões diferentes do mesmo arquivo e depois sobrescrevem uma à outra.

use std::io;
use std::thread;
use std::time::Duration;

use crate::{Context, INTERRUPTED, NO_EDITS, Output, path};

/// Roda `work` com o checkout reservado, de forma síncrona: a espera pela reserva bloqueia a
/// thread até a reserva vagar ou a chamada ser cancelada.
pub fn run(context: &Context, work: impl FnOnce(&Context) -> Result<Output, String>) -> Output {
    reserved(context, work).into()
}

fn reserved(
    context: &Context,
    work: impl FnOnce(&Context) -> Result<Output, String>,
) -> Result<Output, String> {
    {
        // Um checkout montado fora da raiz continua disponível se a raiz do workspace sumiu.
        let shared = if context.workspace_root.is_dir() {
            &context.workspace_root
        } else {
            &context.root
        };
        let root = path::resolve(shared, ".")?;
        loop {
            if context.cancel.is_cancelled() {
                return Err(INTERRUPTED.to_owned());
            }
            match root.try_lock() {
                Ok(()) => break,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => {
                    return Err(format!(
                        "Cannot reserve the checkout for editing: {error}. {NO_EDITS}"
                    ));
                }
            }
        }
        let reservation = Reservation(root);
        if context.cancel.is_cancelled() {
            return Err(INTERRUPTED.to_owned());
        }
        let result = work(context);
        drop(reservation);
        result
    }
}

struct Reservation(path::Resolved);

impl Drop for Reservation {
    fn drop(&mut self) {
        // A reserva termina aqui mesmo se um processo filho herdou o descritor antes do exec.
        let _ = self.0.unlock();
    }
}

#[cfg(test)]
#[path = "mutation_tests.rs"]
mod tests;
