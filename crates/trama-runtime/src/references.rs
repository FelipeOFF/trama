//! As referências do prompt (I39, R13, R19, J04, J30, J32 e J49). O `@` abre uma referência no
//! início de uma linha ou depois de um espaço, até o espaço seguinte e sem a pontuação do fim, como
//! no Claude Code, e cita um destes lugares:
//!
//! - **Resource MCP:** `@servidor:protocolo://caminho`, com o servidor pelo nome conhecido mais
//!   longo antes do `:`. Cada resource citado de um servidor declarado é lido antes de o prompt ser
//!   gravado e entra como um bloco de texto depois dos da pessoa; um que não pôde ser lido recusa o
//!   prompt.
//! - **Ambiente:** o nome exato de um ambiente cadastrado, ou `@localmachine`, que vale sem
//!   cadastro. Vira o link `[@nome](trama://env/<nome>)` no texto, e o nome vence um arquivo com o
//!   mesmo nome.
//! - **Arquivo do checkout:** um caminho exato, ou o final de caminho de um arquivo só, pelo índice
//!   de caminhos que respeita o `.gitignore`. Vira o link `[caminho](worktree://<id>/<caminho>)`,
//!   com o id do checkout: o modelo recebe só o link e lê o arquivo pelas tools, e o agente ACP o
//!   recebe também como `resource_link`. Um final de vários arquivos recusa o prompt com os cinco
//!   melhores pela ordem do fuzzy, e um `@x` só parecido fica como texto.
//!
//! - **Folder of the checkout:** `@file:<path/>`, the exact path ending with `/`, as the mention
//!   picker inserts it (#173), cites an indexed folder and becomes the same `worktree://` link.
//!
//! `@env:` e `@file:` forçam o tipo. `@file:<caminho codificado>` exige o caminho exato no
//! checkout, como numa escolha do seletor. Um forçado sem correspondência recusa o prompt.

use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use trama_core::{CheckoutId, ContentBlock, ThreadId};
use trama_fuzzy::{Lookup, PathIndex};
use trama_mcp::Servers;

use crate::environments::{self, TurnEnvironment};
use crate::mcp::{self, McpSettings};
use crate::runtime::Inner;
use crate::{FileMatch, Runtime, RuntimeError};

/// A pontuação que encerra uma frase e não faz parte do URI citado, como a vírgula em
/// `@srv:file:///a.md, e`.
const TRAILING: [char; 11] = ['.', ',', ';', ':', '!', '?', ')', ']', '}', '"', '\''];

/// O prefixo que força a referência a um ambiente e o que força a um arquivo.
const ENVIRONMENT_PREFIX: &str = "env:";
const FILE_PREFIX: &str = "file:";

/// O começo do link de um ambiente (J49) e o esquema do link de um arquivo do checkout (R13).
const ENVIRONMENT_LINK: &str = "trama://env/";
const FILE_SCHEME: &str = "worktree://";

/// Um resource citado no prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    pub server: String,
    pub uri: String,
}

/// Os resources citados nos textos do prompt, na ordem em que aparecem e sem repetição, dos
/// servidores com os nomes em `servers`. O servidor de uma citação é o do nome mais longo que
/// começa o texto depois do `@` seguido de `:`, como no `/servidor:prompt` (#94), para o nome de
/// um servidor de plugin, `plugin:<plugin>:<servidor>`, valer inteiro.
pub fn mentions(content: &[ContentBlock], servers: &[&str]) -> Vec<Mention> {
    let mut found: Vec<Mention> = Vec::new();
    for token in content.iter().flat_map(tokens) {
        let Some(server) = mcp::longest_prefix(token, servers.iter().copied()) else {
            continue;
        };
        let uri = &token[server.len() + 1..];
        let mention = Mention {
            server: server.to_owned(),
            uri: uri.to_owned(),
        };
        if is_uri(uri) && !found.contains(&mention) {
            found.push(mention);
        }
    }
    found
}

/// Se o prompt pode citar um resource: um `@` seguido de um texto com `://`.
fn cites(content: &[ContentBlock]) -> bool {
    content
        .iter()
        .flat_map(tokens)
        .any(|token| token.contains("://"))
}

/// O texto depois de cada `@` de um bloco de texto.
fn tokens(block: &ContentBlock) -> Vec<&str> {
    let ContentBlock::Text { text } = block else {
        return Vec::new();
    };
    spans(text).into_iter().map(|(_, token)| token).collect()
}

/// A posição de cada `@` do texto no início de uma linha ou depois de um espaço e o texto depois
/// dele, até o espaço seguinte e sem a pontuação do fim.
fn spans(text: &str) -> Vec<(usize, &str)> {
    text.match_indices('@')
        .filter(|(at, _)| {
            text[..*at]
                .chars()
                .next_back()
                .is_none_or(char::is_whitespace)
        })
        .map(|(at, _)| {
            let rest = &text[at + 1..];
            let token = rest[..rest.find(char::is_whitespace).unwrap_or(rest.len())]
                .trim_end_matches(TRAILING);
            (at, token)
        })
        .collect()
}

/// Se o texto é um URI com protocolo e `//`: um esquema que começa com letra e segue com letras,
/// números, `+`, `-` ou `.`.
fn is_uri(text: &str) -> bool {
    let Some((scheme, _)) = text.split_once("://") else {
        return false;
    };
    let mut characters = scheme.chars();
    characters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && characters.all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.')
        })
}

/// Se o `@` pode citar um ambiente ou um arquivo: um texto que não é um URI, deixado ao resource
/// MCP.
fn place_token(token: &str) -> bool {
    !token.is_empty() && !token.contains("://")
}

/// O prompt com as referências a ambiente e a arquivo resolvidas.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct References {
    /// Os blocos do prompt, com cada referência trocada pelo link dela.
    pub content: Vec<ContentBlock>,
    /// Os ambientes citados, na ordem em que aparecem e sem repetição.
    pub environments: Vec<TurnEnvironment>,
}

impl References {
    /// O ambiente principal do turno (R09): o primeiro citado, ou o `@localmachine` sem citação.
    pub fn principal(&self) -> TurnEnvironment {
        self.environments
            .first()
            .cloned()
            .unwrap_or(TurnEnvironment::Local)
    }
}

/// O que um `@` do prompt cita.
enum Cited {
    Environment(TurnEnvironment),
    File(String),
}

/// O que a resolução das referências de um prompt lê: os ambientes cadastrados e, só quando um
/// `@` pode ser um arquivo, o índice do checkout.
struct Resolver<'a> {
    inner: &'a Inner,
    root: &'a Path,
    environments: Vec<String>,
    index: Option<Arc<PathIndex>>,
}

impl Resolver<'_> {
    /// O que `token` cita, `None` quando ele fica como texto, ou o erro de uso de uma referência
    /// ambígua ou forçada sem correspondência.
    async fn cite(&mut self, token: &str) -> Result<Option<Cited>, RuntimeError> {
        if let Some(name) = token.strip_prefix(ENVIRONMENT_PREFIX) {
            return self
                .environment(name)
                .map(|environment| Some(Cited::Environment(environment)))
                .ok_or_else(|| RuntimeError::UnknownEnvironmentReference {
                    name: name.to_owned(),
                });
        }
        if let Some(path) = token.strip_prefix(FILE_PREFIX) {
            if let Some(encoded) = path
                .strip_prefix('<')
                .and_then(|path| path.strip_suffix('>'))
            {
                return self.exact_file(encoded).await.map(Some);
            }
            return match self.file(path).await {
                Lookup::Found(path) => Ok(Some(Cited::File(path))),
                Lookup::Ambiguous(candidates) => Err(ambiguous(token, candidates)),
                Lookup::Missing => Err(RuntimeError::UnmatchedFileReference {
                    path: path.to_owned(),
                }),
            };
        }
        if let Some(environment) = self.environment(token) {
            return Ok(Some(Cited::Environment(environment)));
        }
        match self.file(token).await {
            Lookup::Found(path) => Ok(Some(Cited::File(path))),
            Lookup::Ambiguous(candidates) => Err(ambiguous(token, candidates)),
            Lookup::Missing => Ok(None),
        }
    }

    /// O ambiente com o nome exato: o `@localmachine` ou um cadastrado.
    fn environment(&self, name: &str) -> Option<TurnEnvironment> {
        if name == environments::LOCAL_MACHINE {
            return Some(TurnEnvironment::Local);
        }
        self.environments
            .iter()
            .any(|declared| declared == name)
            .then(|| name.parse().ok().map(TurnEnvironment::Named))
            .flatten()
    }

    /// O arquivo do checkout, esperando o índice só na primeira vez que um `@` precisa dele.
    async fn file(&mut self, reference: &str) -> Lookup {
        self.file_index().await.lookup(reference)
    }

    async fn file_index(&mut self) -> &PathIndex {
        match &mut self.index {
            Some(index) => index,
            index => index.insert(self.inner.files.get(self.root).await),
        }
    }

    async fn exact_file(&mut self, encoded: &str) -> Result<Cited, RuntimeError> {
        let path = decoded(encoded).unwrap_or_else(|| encoded.to_owned());
        let index = self.file_index().await;
        let found = match path.strip_suffix('/') {
            Some(directory) => index.is_directory(directory),
            None => index.paths().binary_search(&path).is_ok(),
        };
        if found {
            return Ok(Cited::File(path));
        }
        Err(RuntimeError::UnmatchedFileReference { path })
    }
}

fn ambiguous(token: &str, candidates: Vec<String>) -> RuntimeError {
    RuntimeError::AmbiguousReference {
        reference: token.to_owned(),
        candidates,
    }
}

/// Resolve as referências a ambiente e a arquivo do prompt no checkout `checkout`, em `root`, do
/// workspace em `workspace_root`. O índice do checkout começa a ser montado em segundo plano, e só
/// um `@` que pode ser um arquivo espera por ele.
pub async fn resolve(
    inner: &Inner,
    checkout: CheckoutId,
    (root, workspace_root): (&Path, Option<&Path>),
    content: Vec<ContentBlock>,
) -> Result<References, RuntimeError> {
    inner.files.start(root);
    let mut references = References {
        content: Vec::with_capacity(content.len()),
        environments: Vec::new(),
    };
    if !content.iter().flat_map(tokens).any(place_token) {
        references.content = content;
        return Ok(references);
    }
    let settings = inner.live_settings(workspace_root)?;
    let mut resolver = Resolver {
        inner,
        root,
        environments: environments::declared(&settings),
        index: None,
    };
    for block in content {
        let ContentBlock::Text { text } = block else {
            references.content.push(block);
            continue;
        };
        let mut linked = String::with_capacity(text.len());
        let mut copied = 0;
        for (at, token) in spans(&text) {
            if !place_token(token) {
                continue;
            }
            let Some(cited) = resolver.cite(token).await? else {
                continue;
            };
            linked.push_str(&text[copied..at]);
            match cited {
                Cited::Environment(environment) => {
                    linked.push_str(&environment_link(&environment));
                    if !references.environments.contains(&environment) {
                        references.environments.push(environment);
                    }
                }
                Cited::File(path) => linked.push_str(&file_link(checkout, &path)),
            }
            copied = at + 1 + token.len();
        }
        linked.push_str(&text[copied..]);
        references.content.push(ContentBlock::Text { text: linked });
    }
    Ok(references)
}

/// O link de um ambiente, pelo nome (J49).
fn environment_link(environment: &TurnEnvironment) -> String {
    let name = environment.name();
    format!("[@{name}]({ENVIRONMENT_LINK}{name})")
}

/// O link de um arquivo do checkout remoto de um ambiente, `trama://env/<nome>/<caminho>`.
pub fn environment_file_link(name: &str, path: &str) -> String {
    format!("{ENVIRONMENT_LINK}{name}/{}", encoded(path))
}

/// O link de um arquivo do checkout, com o caminho no rótulo.
fn file_link(checkout: CheckoutId, path: &str) -> String {
    let mut label = String::with_capacity(path.len());
    for character in path.chars() {
        if matches!(character, '[' | ']' | '\\') {
            label.push('\\');
        }
        label.push(character);
    }
    format!("[{label}]({FILE_SCHEME}{checkout}/{})", encoded(path))
}

/// A menção ao caminho relativo exato, resolvida no checkout do turno quando o prompt for enviado.
pub fn exact_file_mention(path: &str) -> String {
    format!("@{FILE_PREFIX}<{}>", encoded(path))
}

/// O caminho no destino do link, com os caracteres que fechariam o link ou o partiriam em
/// `%XX`.
fn encoded(path: &str) -> String {
    let mut text = String::with_capacity(path.len());
    for character in path.chars() {
        if matches!(character, '%' | '(' | ')' | '[' | ']' | '<' | '>')
            || character.is_whitespace()
            || character.is_control()
        {
            let mut bytes = [0; 4];
            for byte in character.encode_utf8(&mut bytes).bytes() {
                let _ = write!(text, "%{byte:02X}");
            }
        } else {
            text.push(character);
        }
    }
    text
}

/// O caminho do destino de um link, sem os `%XX`, ou `None` quando ele não vale.
fn decoded(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        if byte == b'%' {
            let hex = std::str::from_utf8(after.get(..2)?).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            rest = &after[2..];
        } else {
            bytes.push(byte);
            rest = after;
        }
    }
    String::from_utf8(bytes).ok()
}

/// Os arquivos do checkout `checkout`, em `root`, que o texto cita por link, como `resource_link`
/// para o agente ACP (R19), na ordem e sem repetição. Um link de outro checkout fica de fora.
pub fn resource_links(
    text: &str,
    checkout: CheckoutId,
    root: &Path,
) -> Vec<trama_acp::ResourceLink> {
    let prefix = format!("{FILE_SCHEME}{checkout}/");
    let mut links: Vec<trama_acp::ResourceLink> = Vec::new();
    for (start, _) in text.match_indices(&prefix) {
        let rest = &text[start + prefix.len()..];
        let end = rest
            .find(|character: char| character == ')' || character.is_whitespace())
            .unwrap_or(rest.len());
        let Some(path) = decoded(&rest[..end]) else {
            continue;
        };
        let inside = !path.is_empty()
            && Path::new(&path)
                .components()
                .all(|component| matches!(component, Component::Normal(_)));
        if !inside {
            continue;
        }
        let Ok(uri) = url::Url::from_file_path(root.join(&path)) else {
            continue;
        };
        let link = trama_acp::ResourceLink {
            name: path,
            uri: uri.to_string(),
        };
        if !links.contains(&link) {
            links.push(link);
        }
    }
    links
}

/// O prompt com as referências trocadas pelos links e os resources citados anexados: os blocos
/// que a pessoa escreveu, seguidos de um por resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attached {
    pub content: Vec<ContentBlock>,
    /// Os ambientes citados, na ordem em que aparecem e sem repetição.
    pub environments: Vec<TurnEnvironment>,
    /// Os blocos como a pessoa os escreveu, antes dos links.
    typed: Vec<ContentBlock>,
}

impl Attached {
    /// Os blocos como a pessoa os escreveu, sem os links das referências e sem os resources
    /// anexados (I24).
    pub fn written(&self) -> &[ContentBlock] {
        &self.typed
    }
}

/// O prompt ao checkout `checkout` com as referências a ambiente e a arquivo trocadas pelos links
/// e os resources citados anexados, lidos dos servidores MCP da thread, ou, numa thread que ainda
/// vai nascer, de servidores novos, devolvidos para ela. Os servidores só sobem quando o prompt
/// cita um servidor declarado.
pub async fn attached(
    inner: &Inner,
    thread: Option<ThreadId>,
    checkout: CheckoutId,
    places: &(PathBuf, Option<PathBuf>),
    content: Vec<ContentBlock>,
) -> Result<(Attached, Option<Arc<Servers>>), RuntimeError> {
    let place = (places.0.as_path(), places.1.as_deref());
    let typed = content.clone();
    let references = resolve(inner, checkout, place, content).await?;
    let mut prompt = Attached {
        content: references.content,
        environments: references.environments,
        typed,
    };
    let servers = Box::pin(attach(inner, thread, places, &mut prompt.content)).await?;
    crate::mention_links::attach(inner, &prompt.typed, &mut prompt.content).await?;
    Ok((prompt, servers))
}

async fn attach(
    inner: &Inner,
    thread: Option<ThreadId>,
    (checkout_root, workspace_root): &(PathBuf, Option<PathBuf>),
    content: &mut Vec<ContentBlock>,
) -> Result<Option<Arc<Servers>>, RuntimeError> {
    if !cites(content) {
        return Ok(None);
    }
    let settings = McpSettings::read(&inner.live_settings(workspace_root.as_deref())?)?;
    let list = settings.resolve(inner, Some(checkout_root)).await;
    let cited = if list.enabled {
        mentions(content, &list.names())
    } else {
        Vec::new()
    };
    let Some(servers) = (!cited.is_empty())
        .then(|| mcp::prompt_servers(inner, thread, checkout_root, (&list, settings.timeouts)))
        .flatten()
    else {
        return Ok(None);
    };
    for Mention { server, uri } in cited {
        let connected = list
            .named(&server)
            .map_or(server.as_str(), |found| &found.name);
        match trama_mcp::attach(&servers, connected, &uri).await {
            Ok(text) => content.push(ContentBlock::Text { text }),
            Err(reason) => {
                return Err(RuntimeError::ResourceRefused {
                    server,
                    uri,
                    reason,
                });
            }
        }
    }
    Ok(Some(servers))
}

impl Runtime {
    /// Resolve as referências `@` a ambiente e a arquivo de um prompt ao checkout, sem enviá-lo:
    /// o prompt com os links e os ambientes citados, com o principal. Nada é gravado, e um `@`
    /// ambíguo ou forçado sem correspondência é o mesmo erro de uso do envio.
    pub async fn resolve_references(
        &self,
        checkout: CheckoutId,
        content: Vec<ContentBlock>,
    ) -> Result<References, RuntimeError> {
        let (root, workspace_root) = self.checkout_place(checkout).await?;
        resolve(
            &self.inner,
            checkout,
            (&root, workspace_root.as_deref()),
            content,
        )
        .await
    }

    /// Os `limit` arquivos do checkout que mais casam com `query` pela busca fuzzy (J30), do
    /// melhor para o pior, para o seletor do `@`. Os ignorados pelo `.gitignore` ficam de fora, e
    /// a busca espera o índice do checkout terminar de montar.
    pub async fn search_files(
        &self,
        checkout: CheckoutId,
        query: &str,
        limit: usize,
    ) -> Result<Vec<FileMatch>, RuntimeError> {
        let (root, _) = self.checkout_place(checkout).await?;
        Ok(self.inner.files.get(&root).await.search(query, limit))
    }

    /// Os arquivos do checkout atual da thread para o seletor de menções do compositor.
    pub async fn search_thread_files(
        &self,
        thread: ThreadId,
        query: &str,
        limit: usize,
    ) -> Result<Vec<FileMatch>, RuntimeError> {
        let checkout = self.thread_checkout(thread).await?;
        Ok(self
            .inner
            .files
            .get(&checkout.root)
            .await
            .search(query, limit))
    }

    /// Returns file matches with the root of the checkout or virtual workspace member that
    /// contains each match. The index and paths use the same thread scope.
    pub async fn search_thread_file_paths(
        &self,
        thread: ThreadId,
        query: &str,
        limit: usize,
    ) -> Result<Vec<(PathBuf, String)>, RuntimeError> {
        let scope = self
            .inner
            .db
            .run(move |db| crate::virtual_workspace::thread_scope(db, thread))
            .await?;
        let files = self.inner.files.get(&scope.root).await.search(query, limit);
        Ok(files
            .into_iter()
            .filter_map(|file| {
                if scope.members.is_empty() {
                    return Some((scope.root.clone(), file.path));
                }
                let (alias, path) = file.path.split_once('/')?;
                let member = scope.members.iter().find(|member| member.alias == alias)?;
                Some((member.root.clone(), path.to_owned()))
            })
            .collect())
    }

    /// The files and folders of the thread's current checkout that best match `query`, for the
    /// mention picker's "Files & Directories" (#173); a folder's path ends with `/`.
    pub async fn search_thread_entries(
        &self,
        thread: ThreadId,
        query: &str,
        limit: usize,
    ) -> Result<Vec<FileMatch>, RuntimeError> {
        let checkout = self.thread_checkout(thread).await?;
        Ok(self
            .inner
            .files
            .get(&checkout.root)
            .await
            .search_entries(query, limit))
    }

    /// A raiz do checkout e a do workspace dele.
    async fn checkout_place(
        &self,
        checkout: CheckoutId,
    ) -> Result<(PathBuf, Option<PathBuf>), RuntimeError> {
        self.inner
            .db
            .run(move |db| {
                let checkout = db.checkout(checkout)?;
                let root = db.workspace_root(checkout.workspace_id)?;
                Ok((checkout.root, root))
            })
            .await
    }
}

#[cfg(test)]
#[path = "references_tests.rs"]
mod tests;
