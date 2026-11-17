//! O merge de uma linha do tempo em outra da mesma árvore, e a consulta que diz antes se ele pode
//! acontecer.

use std::path::{Path, PathBuf};

use rusqlite::Transaction;
use trama_core::{CheckoutId, Timeline, TimelineId, TreeId};
use trama_sync::{File, Heads, PostponeReason};

use crate::{Db, DbError, sync, trees};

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

/// Se uma linha do tempo pode ser mesclada em outra.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeAvailability {
    /// As duas linhas do tempo são da mesma árvore: o merge junta a origem no destino.
    Available,
    /// O merge não pode acontecer; quem mostra a ação a desabilita com o motivo.
    Unavailable(MergeUnavailable),
}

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

/// Escreve o resultado do merge no checkout que monta o destino, se ele aceita escrita.
fn write_result(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
    tree: TreeId,
    heads: &Heads,
    files: &[File],
) -> Result<Vec<MergeWarning>, DbError> {
    let root = sync::checkout_root(tx, checkout)?;
    if let Err(error) = trama_sync::check_writable(Path::new(&root)) {
        return Ok(vec![MergeWarning::NotWritable {
            checkout,
            reason: error.to_string(),
        }]);
    }
    let postponed = sync::export(tx, checkout, tree, heads, files)?;
    Ok(postponed
        .into_iter()
        .map(|postponed| MergeWarning::Postponed {
            checkout,
            path: PathBuf::from(postponed.path),
            reason: postponed.reason,
        })
        .collect())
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
            Ok(match decide(&source, &target) {
                Some(reason) => MergeAvailability::Unavailable(reason),
                None => MergeAvailability::Available,
            })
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
        self.write(|tx, clock| {
            let (source, target) = (trees::timeline(tx, source)?, trees::timeline(tx, target)?);
            if let Some(reason) = decide(&source, &target) {
                return Err(reason.into());
            }
            let mut tree = trees::load(tx, target.tree_id, trees::actor(tx)?)?;
            let mut warnings = Vec::new();
            // Nada que esteja só no disco dos checkouts das duas linhas do tempo fica de fora. Um
            // checkout cujo diretório sumiu não tem o que importar nem onde escrever.
            let mounting = trees::mounting(tx, &[source.id, target.id])?;
            let mut available = Vec::new();
            for timeline in [&source, &target] {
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
                    sync::import(tx, &mut tree, mounted.checkout, timeline, clock.now())?;
                    available.push(mounted);
                }
            }
            let heads = tree.union(&trees::heads(tx, source.id)?, &trees::heads(tx, target.id)?)?;
            trees::set_heads(tx, target.id, &heads)?;
            let files = tree.files(&heads)?;
            for mounted in available
                .iter()
                .filter(|mounted| mounted.timeline == target.id)
            {
                warnings.extend(write_result(
                    tx,
                    mounted.checkout,
                    target.tree_id,
                    &heads,
                    &files,
                )?);
            }
            Ok(Merged {
                timeline: trees::timeline(tx, target.id)?,
                warnings,
            })
        })
    }
}
