//! O merge de uma linha do tempo em outra da mesma árvore, e a consulta que diz antes se ele pode
//! acontecer.

use rusqlite::Transaction;
use std::path::PathBuf;
use trama_sync::Tree as Document;

use trama_core::{CheckoutId, Timeline, TimelineId, TreeId};
use trama_sync::{PostponeReason, Postponed};

use crate::sync::{self, DiskWarning};
use crate::{ActionAvailability, Db, DbError, trees};

/// O resultado de um merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged {
    /// A linha do tempo de destino, depois do merge.
    pub timeline: Timeline,
    /// O que a pessoa precisa saber sobre o merge.
    pub warnings: Vec<MergeWarning>,
}

/// Um aviso do merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeWarning {
    /// Um checkout que monta o destino não aceita escrita: o resultado do merge ficou na linha do
    /// tempo e vai para o disco num sync depois que o diretório aceitar escrita.
    NotWritable {
        /// O checkout sem escrita.
        checkout: CheckoutId,
        /// Por que a escrita falhou.
        reason: String,
    },
    /// Um checkout que monta a origem ou o destino está indisponível: o diretório registrado sumiu,
    /// e o merge seguiu sem ele. O resultado vai para o disco dele num sync depois que a pessoa
    /// abrir o checkout no caminho novo.
    CheckoutUnavailable {
        /// O checkout indisponível.
        checkout: CheckoutId,
    },
    /// A escrita deixou um caminho de um checkout do destino como estava, para o próximo sync, pelo
    /// motivo em `reason`.
    Postponed {
        /// O checkout do arquivo.
        checkout: CheckoutId,
        /// O caminho relativo à raiz do checkout.
        path: PathBuf,
        reason: PostponeReason,
    },
}

/// Se uma linha do tempo pode ser mesclada em outra: disponível quando as duas são da mesma árvore.
pub type MergeAvailability = ActionAvailability<MergeUnavailable>;

/// Por que uma linha do tempo não pode ser mesclada em outra.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MergeUnavailable {
    /// A origem e o destino são a mesma linha do tempo.
    #[error("a linha do tempo {timeline} não pode ser mesclada nela mesma")]
    SameTimeline {
        /// A linha do tempo pedida como origem e como destino.
        timeline: TimelineId,
    },
    /// A origem e o destino são de árvores diferentes; o merge só junta linhas do tempo da mesma
    /// árvore.
    #[error(
        "a origem é da árvore {source_tree} e o destino, da árvore {target_tree}; o merge só junta \
         linhas do tempo da mesma árvore"
    )]
    DifferentTrees {
        /// A árvore da origem.
        source_tree: TreeId,
        /// A árvore do destino.
        target_tree: TreeId,
    },
}

impl DiskWarning for MergeWarning {
    fn not_writable(checkout: CheckoutId, reason: String) -> Self {
        Self::NotWritable { checkout, reason }
    }

    fn postponed(checkout: CheckoutId, postponed: Postponed) -> Self {
        Self::Postponed {
            checkout,
            path: PathBuf::from(postponed.path),
            reason: postponed.reason,
        }
    }
}

/// Se a origem pode ser mesclada no destino; a consulta e a ação decidem por esta função.
fn decide(source: &Timeline, target: &Timeline) -> Option<MergeUnavailable> {
    if source.id == target.id {
        return Some(MergeUnavailable::SameTimeline {
            timeline: source.id,
        });
    }
    if source.tree_id != target.tree_id {
        return Some(MergeUnavailable::DifferentTrees {
            source_tree: source.tree_id,
            target_tree: target.tree_id,
        });
    }
    None
}

impl Db {
    /// Se `source` pode ser mesclada em `target`, sem gravar nada.
    ///
    /// Não pode uma linha do tempo nela mesma, nem duas de árvores diferentes.
    pub fn merge_availability(
        &self,
        source: TimelineId,
        target: TimelineId,
    ) -> Result<MergeAvailability, DbError> {
        self.read(|tx| {
            let (source, target) = (trees::timeline(tx, source)?, trees::timeline(tx, target)?);
            Ok(decide(&source, &target).into())
        })
    }

    /// Mescla `source` em `target` e escreve o resultado no disco dos checkouts que montam
    /// `target`. A origem continua viva e editável.
    ///
    /// Antes, importa o disco dos checkouts que montam as duas linhas do tempo. Depois, une os
    /// heads no destino: edições concorrentes no mesmo texto se juntam por caractere, a edição
    /// vence a exclusão concorrente, e dois arquivos no mesmo caminho ficam os dois, o de id maior
    /// com ` (conflito <8 hex do id>)` antes da extensão (as regras de
    /// [`trama_sync::Tree::files`]). A escrita
    /// nunca sobrescreve um arquivo que mudou no disco depois do último sync; ele fica para o
    /// próximo, com [`MergeWarning::Postponed`]. Num checkout sem escrita, o resultado espera na
    /// linha do tempo, com [`MergeWarning::NotWritable`], e vai para o disco num sync depois que o
    /// diretório aceitar escrita.
    ///
    /// Faz o que [`Db::merge_availability`] diz: quando o merge não pode acontecer, não grava nada
    /// e devolve o mesmo motivo.
    pub fn merge_timeline(
        &mut self,
        source: TimelineId,
        target: TimelineId,
    ) -> Result<Merged, DbError> {
        self.write(|tx, clock| merge_in(tx, clock, source, target))
    }
}

/// O merge de [`Db::merge_timeline`] dentro de uma transação que já existe, para quem grava mais
/// alguma coisa junto, como as marcas do checkout isolado.
pub fn merge_in(
    tx: &Transaction<'_>,
    clock: &dyn trama_core::Clock,
    source: TimelineId,
    target: TimelineId,
) -> Result<Merged, DbError> {
    let (source, target) = (trees::timeline(tx, source)?, trees::timeline(tx, target)?);
    if let Some(reason) = decide(&source, &target) {
        return Err(reason.into());
    }
    let mut tree = trees::load(tx, target.tree_id, trees::actor(tx)?)?;
    let mut warnings = Vec::new();
    // Nada que esteja só no disco dos checkouts das duas linhas do tempo fica de fora. Um checkout
    // cujo diretório sumiu não tem o que importar nem onde escrever.
    let mounting = trees::mounting(tx, &[source.id, target.id])?;
    let available = import_mounted(
        tx,
        &mut tree,
        [&source, &target],
        &mounting,
        clock,
        &mut warnings,
    )?;
    let heads = unite(tx, &tree, source.id, target.id)?;
    warnings.extend(write_merged(tx, &target, &tree, &heads, &available)?);
    Ok(Merged {
        timeline: trees::timeline(tx, target.id)?,
        warnings,
    })
}

fn import_mounted<'a>(
    tx: &Transaction<'_>,
    tree: &mut Document,
    timelines: [&Timeline; 2],
    mounting: &'a [trees::Mounting],
    clock: &dyn trama_core::Clock,
    warnings: &mut Vec<MergeWarning>,
) -> Result<Vec<&'a trees::Mounting>, DbError> {
    let mut available = Vec::new();
    for timeline in timelines {
        for mounted in mounting
            .iter()
            .filter(|mounted| mounted.timeline == timeline.id)
        {
            if !mounted.root.is_dir() {
                warnings.push(MergeWarning::CheckoutUnavailable {
                    checkout: mounted.checkout,
                });
                continue;
            }
            sync::import(tx, tree, mounted.checkout, timeline, clock.now())?;
            available.push(mounted);
        }
    }
    Ok(available)
}

fn write_merged(
    tx: &Transaction<'_>,
    target: &Timeline,
    tree: &Document,
    heads: &trama_sync::Heads,
    available: &[&trees::Mounting],
) -> Result<Vec<MergeWarning>, DbError> {
    let mut warnings = Vec::new();
    let files = tree.files(heads)?;
    for mounted in available
        .iter()
        .filter(|mounted| mounted.timeline == target.id)
    {
        warnings.extend(sync::write_disk(
            tx,
            mounted.checkout,
            target.tree_id,
            heads,
            Some(&files),
        )?);
    }
    Ok(warnings)
}

fn unite(
    tx: &Transaction<'_>,
    tree: &Document,
    source: TimelineId,
    target: TimelineId,
) -> Result<trama_sync::Heads, DbError> {
    let heads = tree.union(&trees::heads(tx, source)?, &trees::heads(tx, target)?)?;
    trees::set_heads(tx, target, &heads)?;
    Ok(heads)
}
