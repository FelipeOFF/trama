//! As settings que valem no processo (H53): a última versão válida de cada arquivo.
//!
//! Cada leitura confere os arquivos de novo. Uma versão que vale passa a ser a do arquivo. Uma que
//! não vale, como um JSON quebrado, uma chave que o schema não descreve, um valor fora dele ou uma
//! chave só da instância no workspace, deixa o processo com a última versão válida do arquivo, e os
//! problemas dela ficam guardados até quem acompanha os turnos avisar a pessoa, uma vez por versão.
//! Sem uma versão válida anterior, como na primeira leitura do processo, o arquivo é recusado como
//! em [`Settings::load`].
//!
//! A mudança é percebida na leitura, que relê os arquivos; o turno de provider lê no começo de cada
//! rodada. Um watcher, como o que a interface vai precisar, pode chamar a mesma leitura quando um
//! arquivo muda, sem mudar quem lê as settings. A versão que cada thread aceitou de cada arquivo
//! fica com a thread ([`crate::thread_settings`]).

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::{Map, Value};

use super::{Scope, Settings, SettingsError, SettingsSchema, parse, problems};
use crate::regular_file;

/// A última versão válida de cada arquivo de settings que o processo leu.
#[derive(Debug, Default)]
pub struct LiveSettings {
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    files: HashMap<PathBuf, Kept>,
    /// As versões que não valem, na ordem em que as leituras as acharam, ainda sem aviso.
    rejected: Vec<Rejected>,
}

/// O que o processo guarda de um arquivo.
#[derive(Debug)]
struct Kept {
    /// O que a última leitura achou no arquivo.
    seen: Seen,
    /// As settings da última versão do arquivo que valeu.
    valid: Map<String, Value>,
}

/// O que uma leitura achou no arquivo, para perceber a mudança.
#[derive(Debug, PartialEq, Eq)]
enum Seen {
    Missing,
    Bytes(Vec<u8>),
    /// O arquivo existe, mas não pôde ser lido, com o motivo.
    Unreadable(String),
}

/// Um arquivo de settings que mudou para uma versão que não vale: o processo segue com a última
/// versão válida dele.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejected {
    pub file: PathBuf,
    /// Os problemas da versão, cada um com a chave e o arquivo.
    pub problems: Vec<String>,
}

/// Os problemas de uma versão que não vale: o primeiro, que recusa o arquivo sem versão válida
/// anterior, e o texto de todos.
struct Refused {
    first: SettingsError,
    messages: Vec<String>,
}

impl Refused {
    fn one(problem: SettingsError) -> Self {
        Self {
            messages: vec![problem.to_string()],
            first: problem,
        }
    }

    fn of(problems: Vec<SettingsError>) -> Option<Self> {
        let messages = problems.iter().map(ToString::to_string).collect();
        problems
            .into_iter()
            .next()
            .map(|first| Self { first, messages })
    }
}

impl LiveSettings {
    /// As settings destes arquivos que valem agora, do que vale menos para o que vale mais: a
    /// versão de cada um, ou a última versão válida dele quando a atual não vale. Um arquivo que
    /// nunca teve versão válida neste processo é recusado com o primeiro problema.
    pub fn read<P: Into<PathBuf>>(
        &self,
        files: impl IntoIterator<Item = (Scope, P)>,
    ) -> Result<Settings, SettingsError> {
        let schema = SettingsSchema::trama()?;
        let mut state = self.lock();
        let layers = files
            .into_iter()
            .map(|(scope, file)| state.layer(schema, scope, file.into()))
            .collect::<Result<_, _>>();
        drop(state);
        Ok(Settings::from_files(layers?))
    }

    /// As versões que não valem que as leituras acharam desde a última vez, para o aviso.
    pub fn take_rejected(&self) -> Vec<Rejected> {
        std::mem::take(&mut self.lock().rejected)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    /// A camada do arquivo que vale agora.
    fn layer(
        &mut self,
        schema: &SettingsSchema,
        scope: Scope,
        file: PathBuf,
    ) -> Result<(Scope, PathBuf, Map<String, Value>), SettingsError> {
        let (seen, version) = version(schema, scope, &file);
        let values = match version {
            Ok(values) => {
                let valid = values.clone();
                self.files.insert(file.clone(), Kept { seen, valid });
                values
            }
            Err(refused) => match self.files.get_mut(&file) {
                Some(kept) => {
                    if kept.seen != seen {
                        kept.seen = seen;
                        self.rejected.push(Rejected {
                            file: file.clone(),
                            problems: refused.messages,
                        });
                    }
                    kept.valid.clone()
                }
                None => return Err(refused.first),
            },
        };
        Ok((scope, file, values))
    }
}

/// O que a leitura acha no arquivo e as settings dele, ou os problemas da versão que não vale. Um
/// arquivo que não existe não tem nenhuma chave.
fn version(
    schema: &SettingsSchema,
    scope: Scope,
    file: &Path,
) -> (Seen, Result<Map<String, Value>, Refused>) {
    match regular_file::read(file) {
        Ok(bytes) => {
            let checked = checked(schema, scope, file, &bytes);
            (Seen::Bytes(bytes), checked)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => (Seen::Missing, Ok(Map::new())),
        Err(source) => {
            let seen = Seen::Unreadable(source.to_string());
            let path = file.to_path_buf();
            (
                seen,
                Err(Refused::one(SettingsError::Read { path, source })),
            )
        }
    }
}

fn checked(
    schema: &SettingsSchema,
    scope: Scope,
    file: &Path,
    bytes: &[u8],
) -> Result<Map<String, Value>, Refused> {
    let values = parse(file, bytes).map_err(Refused::one)?;
    match Refused::of(problems(schema, &values, scope, file)) {
        Some(refused) => Err(refused),
        None => Ok(values),
    }
}
