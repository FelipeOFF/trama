//! O `InstructionsLoaded` no turno de provider (I42 do grill do M4b).
//!
//! No primeiro turno da thread no processo, o evento dispara para cada arquivo de instruções que o
//! prompt de sistema leva, na ordem em que ele os leva, com o `load_reason` `session_start`. Os
//! turnos seguintes releem os arquivos (H16), e o evento dispara de novo só para o arquivo que
//! entrou ou cujo texto mudou, com o mesmo motivo, porque ele volta ao prompt no começo do turno.
//! Cada instrução aninhada que uma tool anexa dispara com `nested_traversal`, e o arquivo que a
//! tool tocou vai em `trigger_file_path`. O `memory_type` é `User` nos arquivos pessoais e
//! `Project` nos do projeto e nos aninhados.
//!
//! O evento só observa: os arquivos disparam um depois do outro, e os avisos dos hooks ficam no
//! transcript, junto do turno ou do resultado da tool que anexou o arquivo.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use serde_json::Map;
use trama_core::{ContentBlock, HookEvent, HookNotice, Role};
use trama_hooks::Firing;
use trama_llm::CancellationToken;

use crate::RuntimeError;
use crate::hooks::Hooks;
use crate::instructions::Instructions;
use crate::nested::Attached;
use crate::round::TurnContext;
use crate::turn_end::{self, declares};

/// O motivo de um arquivo que o prompt de sistema leva.
const AT_START: &str = "session_start";

/// O motivo de uma instrução aninhada que uma tool anexou.
const NESTED: &str = "nested_traversal";

/// O `memory_type` de um arquivo pessoal.
const USER: &str = "User";

/// O `memory_type` de um arquivo do projeto.
const PROJECT: &str = "Project";

/// Um arquivo de instruções que o prompt de sistema do turno leva.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    pub path: PathBuf,
    /// Se o arquivo é pessoal, e não do projeto.
    pub personal: bool,
    /// O texto do arquivo, resumido para perceber a mudança.
    pub fingerprint: u64,
}

/// Os arquivos que o prompt de sistema leva, os pessoais antes dos do projeto.
pub fn loaded(instructions: &Instructions) -> Vec<Loaded> {
    let each = |personal: bool| {
        move |instruction: &crate::instructions::Instruction| {
            let mut hasher = DefaultHasher::new();
            instruction.text.hash(&mut hasher);
            Loaded {
                path: instruction.path.clone(),
                personal,
                fingerprint: hasher.finish(),
            }
        }
    };
    instructions
        .personal
        .iter()
        .map(each(true))
        .chain(instructions.project.iter().map(each(false)))
        .collect()
}

/// Os arquivos que cada thread leu no processo, para o evento disparar só no que entra ou muda.
#[derive(Debug, Default)]
pub struct Seen(HashMap<PathBuf, u64>);

impl Seen {
    /// Os arquivos que entraram ou mudaram desde a última leitura da thread, que passa a ser esta.
    pub fn fresh(&mut self, files: Vec<Loaded>) -> Vec<Loaded> {
        let previous = std::mem::take(&mut self.0);
        self.0 = files
            .iter()
            .map(|file| (file.path.clone(), file.fingerprint))
            .collect();
        files
            .into_iter()
            .filter(|file| previous.get(&file.path) != Some(&file.fingerprint))
            .collect()
    }
}

/// Dispara, na primeira rodada do turno, o `InstructionsLoaded` de cada arquivo do prompt de
/// sistema que entrou ou mudou para a thread no processo, e grava os avisos dos hooks.
pub async fn opened(context: &mut TurnContext) -> Result<(), RuntimeError> {
    let files = std::mem::take(&mut context.instruction_files);
    let fresh = context
        .inner
        .sessions
        .fresh_instructions(context.turn.thread_id, files);
    if fresh.is_empty() || !declares(&context.hooks, HookEvent::InstructionsLoaded) {
        return Ok(());
    }
    let Some(hooks) = context.turn_hooks() else {
        return Ok(());
    };
    let mut notices = Vec::new();
    for file in fresh {
        let memory = if file.personal { USER } else { PROJECT };
        let firing = firing(&file.path, memory, AT_START, None);
        notices.extend(hooks.fire(&firing, &context.cancel).await.notices);
    }
    if notices.is_empty() {
        return Ok(());
    }
    let content = notices.into_iter().map(ContentBlock::Hook).collect();
    turn_end::append(context, Role::User, content).await
}

/// Dispara o `InstructionsLoaded` de cada instrução aninhada que uma tool anexou e devolve os
/// avisos dos hooks.
pub async fn nested(
    hooks: &Hooks,
    attached: &[Attached],
    cancel: &CancellationToken,
) -> Vec<HookNotice> {
    let mut notices = Vec::new();
    if !hooks.declares(HookEvent::InstructionsLoaded) {
        return notices;
    }
    for file in attached {
        let firing = firing(&file.path, PROJECT, NESTED, Some(&file.trigger));
        notices.extend(hooks.fire(&firing, cancel).await.notices);
    }
    notices
}

fn firing(path: &Path, memory: &str, reason: &str, trigger: Option<&Path>) -> Firing {
    let mut fields = Map::new();
    fields.insert("file_path".to_owned(), path.display().to_string().into());
    fields.insert("memory_type".to_owned(), memory.into());
    fields.insert("load_reason".to_owned(), reason.into());
    if let Some(trigger) = trigger {
        fields.insert(
            "trigger_file_path".to_owned(),
            trigger.display().to_string().into(),
        );
    }
    Firing {
        event: HookEvent::InstructionsLoaded,
        subject: Some(reason.to_owned()),
        aliases: Vec::new(),
        fields,
    }
}
