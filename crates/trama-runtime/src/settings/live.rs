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
//! arquivo muda, sem mudar quem lê as settings.
//!
//! Uma versão nova que vale e muda as settings do arquivo fica guardada como [`Changed`] até a
//! rodada disparar o `ConfigChange` dela (I42 do grill do M4b). Se um hook barra a mudança, o
//! processo volta à versão anterior do arquivo ([`LiveSettings::revert`]) e segue nela até o
//! arquivo mudar de novo.
//!
//! Os arquivos do Claude Code de onde vêm hooks, plugins e servidores MCP passam pelo mesmo
//! caminho ([`LiveSettings::claude`]), só na parte que o Trama lê de cada um: uma mudança no resto,
//! como nas permissões ou no que o Claude Code grava no `~/.claude.json`, não conta. Um arquivo
//! desses que não vale fica de fora, com o problema, como na leitura direta.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::{Map, Value};

use trama_extensions::{ClaudeFile, ClaudeFiles, ClaudeRead};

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
    /// A parte que o Trama lê de cada arquivo do Claude Code.
    claude: HashMap<ClaudeFile, ClaudeKept>,
    /// As versões que não valem, na ordem em que as leituras as acharam, ainda sem aviso.
    rejected: Vec<Rejected>,
    /// Os arquivos que mudaram para outra versão que vale, na ordem em que as leituras os acharam,
    /// ainda sem o `ConfigChange`.
    changed: Vec<Changed>,
}

/// O que o processo guarda de um arquivo.
#[derive(Debug)]
struct Kept {
    /// O que a última leitura achou no arquivo.
    seen: Seen,
    /// As settings da última versão do arquivo que valeu.
    valid: Map<String, Value>,
}

/// O que o processo guarda da parte de um arquivo do Claude Code que o Trama lê.
#[derive(Debug)]
struct ClaudeKept {
    kept: Kept,
    /// Por que a versão que a última leitura achou não vale; ela fica de fora até o arquivo mudar.
    problem: Option<String>,
}

/// Um arquivo de settings que o processo lê: um do Trama, inteiro, ou a parte de um arquivo do
/// Claude Code que o Trama lê.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Trama(Scope),
    Claude(ClaudeFile),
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

/// Um arquivo de settings que mudou para outra versão que vale, com as settings de antes e as de
/// agora. Várias mudanças do mesmo arquivo antes do `ConfigChange` contam como uma, da primeira
/// versão à última.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    pub source: Source,
    pub file: PathBuf,
    /// As settings da versão que valia antes.
    pub previous: Map<String, Value>,
    /// As settings da versão nova.
    pub current: Map<String, Value>,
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

    /// A parte que o Trama lê de cada arquivo do Claude Code, na versão que vale no processo, ou
    /// por que o arquivo não vale.
    pub fn claude(&self, files: Vec<ClaudeFile>) -> ClaudeFiles {
        let mut state = self.lock();
        let files = files
            .into_iter()
            .map(|file| {
                let read = state.claude(&file);
                (file, read)
            })
            .collect();
        ClaudeFiles { files }
    }

    /// As mudanças destes arquivos do Trama e do Claude Code que as leituras acharam desde a
    /// última vez, para o `ConfigChange`; as dos outros arquivos ficam para quem os lê.
    pub fn take_changed(&self, files: &[(Scope, PathBuf)], claude: &[ClaudeFile]) -> Vec<Changed> {
        let mut state = self.lock();
        let (taken, left) = std::mem::take(&mut state.changed)
            .into_iter()
            .partition(|change| match &change.source {
                Source::Trama(_) => files.iter().any(|(_, file)| *file == change.file),
                Source::Claude(file) => claude.contains(file),
            });
        state.changed = left;
        taken
    }

    /// Volta o arquivo às settings de antes da mudança, como se a última versão dele não valesse:
    /// o processo segue nelas até o arquivo mudar de novo.
    pub fn revert(&self, change: &Changed) {
        let mut state = self.lock();
        let kept = match &change.source {
            Source::Trama(_) => state.files.get_mut(&change.file),
            Source::Claude(file) => state.claude.get_mut(file).map(|claude| &mut claude.kept),
        };
        if let Some(kept) = kept {
            change.previous.clone_into(&mut kept.valid);
        }
        drop(state);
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
        let read = regular_file::read(&file);
        let seen = Seen::of(&read);
        if let Some(kept) = self.files.get(&file)
            && kept.seen == seen
        {
            return Ok((scope, file, kept.valid.clone()));
        }
        let values = match checked(schema, scope, &file, read) {
            Ok(values) => {
                if let Some(kept) = self.files.get(&file) {
                    let previous = kept.valid.clone();
                    self.change(Source::Trama(scope), &file, &previous, &values);
                }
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

    /// A parte que o Trama lê do arquivo do Claude Code na versão que vale, ou por que a versão
    /// que a leitura achou não vale. A comparação segue com a última versão que valeu.
    fn claude(&mut self, file: &ClaudeFile) -> ClaudeRead {
        let read = regular_file::read(file.file());
        let seen = Seen::of(&read);
        if let Some(kept) = self.claude.get(file)
            && kept.kept.seen == seen
        {
            return kept
                .problem
                .clone()
                .map_or_else(|| Ok(kept.kept.valid.clone()), Err);
        }
        let loaded = file.load(read);
        let previous = self.claude.get(file).map(|kept| kept.kept.valid.clone());
        let (valid, problem) = match &loaded {
            Ok(values) => {
                if let Some(previous) = &previous {
                    let source = Source::Claude(file.clone());
                    self.change(source, file.file(), previous, values);
                }
                (values.clone(), None)
            }
            Err(problem) => (previous.unwrap_or_default(), Some(problem.clone())),
        };
        let kept = Kept { seen, valid };
        self.claude
            .insert(file.clone(), ClaudeKept { kept, problem });
        loaded
    }

    /// Guarda a mudança do arquivo de `previous` para `current`, somada à que ainda espera o
    /// `ConfigChange`; uma volta às settings de antes desfaz a mudança.
    fn change(
        &mut self,
        source: Source,
        file: &Path,
        previous: &Map<String, Value>,
        current: &Map<String, Value>,
    ) {
        let found = self
            .changed
            .iter()
            .position(|change| change.source == source && change.file == file);
        match found {
            Some(index) if self.changed[index].previous == *current => {
                self.changed.remove(index);
            }
            Some(index) => current.clone_into(&mut self.changed[index].current),
            None if previous != current => self.changed.push(Changed {
                source,
                file: file.to_path_buf(),
                previous: previous.clone(),
                current: current.clone(),
            }),
            None => {}
        }
    }
}

impl Seen {
    /// O que a leitura do arquivo achou.
    fn of(read: &io::Result<Vec<u8>>) -> Self {
        match read {
            Ok(bytes) => Self::Bytes(bytes.clone()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::Missing,
            Err(error) => Self::Unreadable(error.to_string()),
        }
    }
}

/// As settings do que a leitura achou, ou os problemas da versão que não vale. Um arquivo que não
/// existe não tem nenhuma chave.
fn checked(
    schema: &SettingsSchema,
    scope: Scope,
    file: &Path,
    read: io::Result<Vec<u8>>,
) -> Result<Map<String, Value>, Refused> {
    let bytes = match read {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(source) => {
            let path = file.to_path_buf();
            return Err(Refused::one(SettingsError::Read { path, source }));
        }
    };
    let values = parse(file, &bytes).map_err(Refused::one)?;
    match Refused::of(problems(schema, &values, scope, file)) {
        Some(refused) => Err(refused),
        None => Ok(values),
    }
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
