//! O progresso das threads filhas no `trama run` (H11): o que cada subagente faz aparece no
//! stderr, recuado abaixo de quem o abriu.

use std::collections::BTreeMap;

use trama_core::ThreadId;
use trama_core::external::ExternalEvent;

use crate::external::{External, Shown};

/// O que já apareceu de cada thread filha do turno.
#[derive(Debug)]
pub struct Children {
    threads: BTreeMap<ThreadId, Child>,
}

#[derive(Debug)]
struct Child {
    /// Quantos níveis a filha fica abaixo da thread do turno: 1 numa filha dela.
    depth: usize,
    external: External,
}

impl Children {
    pub const fn new() -> Self {
        Self {
            threads: BTreeMap::new(),
        }
    }

    /// O nível da filha que começou a trabalhar, um abaixo da mãe dela.
    pub fn started(&mut self, thread: ThreadId, parent: ThreadId) -> usize {
        let depth = self.threads.get(&parent).map_or(0, |mother| mother.depth) + 1;
        self.child(thread, depth).depth
    }

    /// O nível da filha e o que o evento dela mostra, se mostra algo.
    pub fn show(&mut self, thread: ThreadId, event: &ExternalEvent) -> Option<(usize, Shown)> {
        let child = self.child(thread, 1);
        Some((child.depth, child.external.show(event)?))
    }

    fn child(&mut self, thread: ThreadId, depth: usize) -> &mut Child {
        self.threads.entry(thread).or_insert_with(|| Child {
            depth,
            external: External::new(),
        })
    }
}

/// O recuo de um nível.
pub fn indent(depth: usize) -> String {
    "  ".repeat(depth)
}
