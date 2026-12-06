//! As famílias das threads do Delta (#195, L128): quem é filha de quem, pelo `thread tree` e,
//! quando a árvore não diz, pelo `parent` do `thread data`.
//!
//! Uma filha com `agent_spawned` vira subagente nativo da mãe; as outras viram forks. A
//! conversão de uma thread usa a família para achar no Trama a thread que mandou uma
//! `AgentMessage` e a filha que uma tool de spawn abriu.

use std::collections::{BTreeMap, BTreeSet};

use trama_core::ThreadId;

use super::formats::{RelatedThreadId, ThreadIdentity, TreeNode, listed_thread_id};
use super::report::{Export, ExportedThread};

/// A mãe de uma thread do Delta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parent {
    /// O id da mãe no Delta.
    pub id: String,
    /// Se a filha é de um subagente da mãe.
    pub agent_spawned: bool,
    /// Até onde o `buffer` da filha é o transcript herdado da mãe.
    pub inherited_end: Option<u64>,
}

impl Parent {
    /// O tipo da ligação, numa palavra para a pessoa.
    pub const fn kind(&self) -> &'static str {
        if self.agent_spawned {
            "subagente"
        } else {
            "fork"
        }
    }

    /// O tipo da ligação no JSON.
    pub const fn code(&self) -> &'static str {
        if self.agent_spawned {
            "subagent"
        } else {
            "fork"
        }
    }
}

/// As threads de uma exportação e quem é filha de quem.
#[derive(Debug, Clone, Default)]
pub struct Family {
    ids: BTreeSet<String>,
    /// Uma identidade repetida para IDs diferentes fica sem correspondência.
    timelines: BTreeMap<ThreadIdentity, Option<String>>,
    /// O nome de cada thread, pela árvore ou pelo `thread list`.
    names: BTreeMap<String, String>,
    parents: BTreeMap<String, Parent>,
    archived_in_tree: BTreeMap<String, bool>,
}

impl Family {
    /// A família das threads lidas.
    pub fn of(export: &Export) -> Self {
        Self::with_imported(export, std::iter::empty())
    }

    /// Inclui os IDs já conhecidos pelo Trama, mesmo fora do inventário atual.
    pub(super) fn with_imported<'a>(
        export: &Export,
        imported: impl Iterator<Item = &'a str>,
    ) -> Self {
        let mut family = Self::default();
        for id in imported {
            family.remember_id(id);
        }
        for node in tree_nodes(export) {
            family.remember_id(&node.id);
            if let Some(parent) = &node.parent_id {
                family.remember_id(parent);
            }
        }
        for thread in &export.threads {
            family.remember_id(&thread.listed.id);
            if let Some(name) = thread.listed.name.as_ref().filter(|name| !name.is_empty()) {
                family.names.insert(thread.listed.id.clone(), name.clone());
            }
        }
        for thread in &export.threads {
            if let Some(parent) = family.data_parent(thread) {
                family.parents.insert(thread.listed.id.clone(), parent);
            }
        }
        for node in tree_nodes(export) {
            family
                .archived_in_tree
                .insert(node.id.clone(), node.archived);
            if let Some(name) = node.name.as_ref().filter(|name| !name.is_empty()) {
                family.names.insert(node.id.clone(), name.clone());
            }
            let Some(parent) = node.parent_id.clone() else {
                continue;
            };
            let inherited_end = family
                .parents
                .get(&node.id)
                .and_then(|known| known.inherited_end);
            family.parents.insert(
                node.id.clone(),
                Parent {
                    id: parent,
                    agent_spawned: node.agent_spawned,
                    inherited_end,
                },
            );
        }
        family
    }

    /// A mãe pelo `parent` do `data`, com o id dela no `thread list`.
    fn data_parent(&self, thread: &ExportedThread) -> Option<Parent> {
        let parent = thread.content.as_ref().ok()?.data.parent.as_ref()?;
        let id = self.resolve(parent.thread_id.as_ref()?).or_else(|| {
            match parent.thread_id.as_ref()? {
                RelatedThreadId::Text(id) => Some(id.as_str()),
                RelatedThreadId::History { .. } => None,
            }
        })?;
        Some(Parent {
            id: id.to_owned(),
            agent_spawned: parent.agent_spawned,
            inherited_end: parent.inherited_end(),
        })
    }

    /// A mãe da thread `id`.
    pub fn parent(&self, id: &str) -> Option<&Parent> {
        self.parents.get(id)
    }

    fn remember_id(&mut self, id: &str) {
        if self.ids.insert(id.to_owned())
            && let Some(identity) = listed_thread_id(id)
        {
            self.timelines
                .entry(identity)
                .and_modify(|known| *known = None)
                .or_insert_with(|| Some(id.to_owned()));
        }
    }

    /// O id da thread que a referência aponta.
    pub fn resolve(&self, related: &RelatedThreadId) -> Option<&str> {
        match related {
            RelatedThreadId::Text(id) => self.ids.get(id).map(String::as_str),
            RelatedThreadId::History { .. } => self.timelines.get(&related.identity()?)?.as_deref(),
        }
    }

    /// A árvore pode listar uma filha que ficou fora do inventário.
    pub(super) fn tree_children(&self) -> impl Iterator<Item = (&str, &str, bool, &Parent)> {
        self.parents.iter().filter_map(|(id, parent)| {
            let archived = *self.archived_in_tree.get(id)?;
            let title = self.names.get(id).unwrap_or(id);
            Some((id.as_str(), title.as_str(), archived, parent))
        })
    }

    /// As filhas de subagente da thread `id`, com o nome de cada uma.
    pub fn spawned<'a>(&'a self, id: &'a str) -> impl Iterator<Item = (&'a str, Option<&'a str>)> {
        self.parents
            .iter()
            .filter(move |(_, parent)| parent.agent_spawned && parent.id == id)
            .map(|(child, _)| (child.as_str(), self.names.get(child).map(String::as_str)))
    }

    /// Quantas mães a thread tem acima dela; um ciclo nos dados para na volta.
    pub fn depth(&self, id: &str) -> usize {
        let mut depth = 0;
        let mut current = id;
        while let Some(parent) = self.parents.get(current) {
            depth += 1;
            if depth > self.parents.len() {
                break;
            }
            current = &parent.id;
        }
        depth
    }
}

fn tree_nodes(export: &Export) -> impl Iterator<Item = &TreeNode> {
    export
        .threads
        .iter()
        .filter_map(|thread| thread.content.as_ref().ok())
        .flat_map(|content| &content.tree)
        .flat_map(|tree| &tree.threads)
}

/// O que a conversão de uma thread sabe das outras: a família e a thread do Trama de cada uma
/// que já entrou.
#[derive(Debug, Clone, Copy, Default)]
pub struct Relatives<'a> {
    family: Option<&'a Family>,
    /// O id da thread no Delta.
    id: &'a str,
    trama: Option<&'a BTreeMap<String, ThreadId>>,
}

impl<'a> Relatives<'a> {
    /// A thread `id` na família, com as threads do Trama das que já entraram.
    pub const fn new(
        family: &'a Family,
        id: &'a str,
        trama: Option<&'a BTreeMap<String, ThreadId>>,
    ) -> Self {
        Self {
            family: Some(family),
            id,
            trama,
        }
    }

    /// O id no Delta da thread que mandou uma mensagem: pela referência ou, sem ela, pela filha
    /// de subagente com o título dado, quando só uma tem.
    pub fn sender(
        &self,
        related: Option<&RelatedThreadId>,
        title: Option<&str>,
    ) -> Option<&'a str> {
        let family = self.family?;
        if let Some(related) = related {
            return family.resolve(related);
        }
        let title = title?;
        let mut named = family
            .spawned(self.id)
            .filter(|(_, name)| *name == Some(title));
        let (id, _) = named.next()?;
        named.next().is_none().then_some(id)
    }

    /// A thread do Trama da thread `id` do Delta, quando ela já entrou.
    pub fn trama(&self, id: &str) -> Option<ThreadId> {
        self.trama?.get(id).copied()
    }

    /// O id no Trama de uma filha de subagente desta thread.
    pub(super) fn spawned_child(&self, id: &str) -> Option<ThreadId> {
        let parent = self.family?.parent(id)?;
        if parent.agent_spawned && parent.id == self.id {
            self.trama(id)
        } else {
            None
        }
    }
}
