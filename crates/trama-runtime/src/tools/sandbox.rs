//! O sandbox do terminal (H13): ligado, cada comando roda pelo `sandbox-exec` do macOS com um
//! perfil escrito pelo Trama. O comando lê o disco inteiro e usa a rede livre, mas só escreve no
//! checkout, na pasta temporária dos comandos e nos caches de pacote; a config, os hooks e os
//! attributes do git ficam só leitura, inclusive os do git real de um checkout que é worktree, que
//! fica gravável para o commit funcionar.
//!
//! O perfil é montado a cada comando e não confia no que um comando anterior gravou: o git real
//! fora do checkout só fica gravável quando confirma que é dele, e os ponteiros que levam até ele
//! (`.git` e `commondir`) ficam só leitura. Renomear um diretório no caminho de um arquivo
//! protegido e escrever pelo symlink que leva a ele também são recusados.
//!
//! O sandbox só existe no macOS. Ligado em outra plataforma, ou sem o `sandbox-exec`, o comando
//! não roda: a pessoa nunca acha que está protegida sem estar.

use std::ffi::{OsStr, OsString};
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

/// O programa que aplica o perfil e roda o comando dentro dele.
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// Os caches de pacote, relativos à pasta home, onde o comando pode escrever para baixar e
/// compilar dependências. São só os stores e caches de dados: as pastas onde os gerenciadores
/// guardam o próprio código, como `~/Library/pnpm` e `~/.pub-cache/bin`, ficam de fora, porque o
/// que um comando alterasse ali rodaria depois fora do sandbox.
const CACHES: [&str; 16] = [
    "Library/Caches",
    ".cache",
    ".cargo/registry",
    ".cargo/git",
    ".npm",
    "Library/pnpm/store",
    ".yarn/berry/cache",
    ".bun/install/cache",
    "go/pkg/mod",
    ".gradle/caches",
    ".m2/repository",
    ".pub-cache/hosted",
    ".pub-cache/hosted-hashes",
    ".pub-cache/git",
    ".pub-cache/_temp",
    ".cocoapods/repos",
];

/// O código dos gerenciadores de pacote guardado dentro dos caches liberados, relativo à pasta
/// home, que fica só leitura: os gerenciadores que o Corepack baixa e as toolchains que o Go
/// baixa para o módulo e roda no lugar do `go` instalado.
const PACKAGE_MANAGER_CODE: [&str; 3] = [
    r"\.cache/node/corepack(/.*)?",
    r"go/pkg/mod/golang\.org/toolchain@[^/]*(/.*)?",
    r"go/pkg/mod/cache/download/golang\.org/toolchain(/.*)?",
];

/// Os arquivos de um diretório git que um comando no sandbox não altera, porque o git os segue
/// depois fora do sandbox: a config, os hooks, os attributes e o `commondir`, que leva à config
/// comum das worktrees; também os das worktrees e dos submódulos guardados nele.
const GIT_PROTECTED: &str = r"((modules/.+|worktrees/[^/]+)/)?(config|config\.worktree|commondir|info/attributes|hooks(/.*)?)";

/// As entradas de diretório no caminho até os arquivos protegidos, a partir do diretório git, que
/// também ficam só leitura: renomear uma delas trocaria o que fica embaixo sem escrever em nenhum
/// caminho protegido.
const GIT_ENTRIES: &str = r"(/(info|modules|worktrees(/[^/]+)?))?";

/// Os arquivos protegidos de um diretório git que podem ser symlinks, com o que protege também o
/// que fica embaixo deles.
const GIT_FILES: [(&str, &str); 6] = [
    ("config", ""),
    ("config.worktree", ""),
    ("commondir", ""),
    ("info", ""),
    ("info/attributes", ""),
    ("hooks", "(/.*)?"),
];

/// A config global do git, relativa à pasta home, com o que protege também o que fica embaixo.
const GLOBAL_GIT_CONFIG: [(&str, &str); 2] = [(".gitconfig", ""), (".config/git", "(/.*)?")];

/// A base do perfil: nega tudo e libera o que um comando de desenvolvimento usa. As regras de
/// escrita vêm depois, montadas para cada comando.
const BASE: &str = r#"(version 1)
(deny default)

; O comando roda outros programas, mas só sinaliza os processos do próprio sandbox.
(allow process-exec* process-fork)
(allow process-info*)
(allow signal (target same-sandbox))

; Lê o disco inteiro.
(allow file-read*)

; O terminal do comando e os dispositivos que todo programa abre.
(allow pseudo-tty)
(allow file-write-data file-ioctl
  (literal "/dev/null")
  (literal "/dev/zero")
  (literal "/dev/tty")
  (literal "/dev/ptmx")
  (literal "/dev/dtracehelper")
  (regex #"^/dev/ttys[0-9]+$")
  (regex #"^/dev/fd/[0-9]+$"))

; O sistema: parâmetros do kernel, preferências, memória compartilhada e semáforos.
(allow sysctl-read)
(allow user-preference-read)
(allow ipc-posix-shm-read-data ipc-posix-shm-read-metadata ipc-posix-shm-write-data ipc-posix-sem)

; Os serviços que um comando de terminal consulta: usuários e grupos, as pastas por usuário, as
; preferências, os logs, as notificações e a lista de processos; e, para a rede, a configuração,
; o DNS e a validação de certificados. O LaunchServices fica de fora: com ele, `open` subiria um
; app fora do sandbox.
(allow mach-lookup
  (global-name "com.apple.system.opendirectoryd.libinfo")
  (global-name "com.apple.system.opendirectoryd.membership")
  (global-name "com.apple.bsd.dirhelper")
  (global-name "com.apple.cfprefsd.daemon")
  (global-name "com.apple.cfprefsd.agent")
  (global-name "com.apple.logd")
  (global-name "com.apple.diagnosticd")
  (global-name "com.apple.system.logger")
  (global-name "com.apple.system.notification_center")
  (global-name "com.apple.sysmond")
  (global-name "com.apple.SystemConfiguration.configd")
  (global-name "com.apple.SystemConfiguration.DNSConfiguration")
  (global-name "com.apple.dnssd.service")
  (global-name "com.apple.networkd")
  (global-name "com.apple.trustd")
  (global-name "com.apple.trustd.agent")
  (global-name "com.apple.SecurityServer")
  (global-name "com.apple.ocspd"))

; A rede, livre.
(allow network*)
(allow system-socket)
"#;

/// Por que o sandbox não pôde ser montado; o comando não roda.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SandboxError {
    /// A plataforma não tem sandbox de terminal.
    #[error("there is no terminal sandbox on {0}; it exists only on macOS")]
    UnsupportedPlatform(String),
    /// O macOS está sem o `sandbox-exec`.
    #[error("{SANDBOX_EXEC} is missing")]
    Missing,
}

/// Onde um comando no sandbox pode escrever.
#[derive(Debug, Clone)]
pub struct Policy {
    /// As pastas onde ele escreve: o checkout, a pasta temporária, os caches e o git real de um
    /// checkout que é worktree ou submódulo.
    writable: Vec<PathBuf>,
    /// As expressões regulares dos caminhos que ficam só leitura dentro delas.
    protected: Vec<String>,
}

impl Policy {
    /// A política de um comando no checkout `root`, com a pasta temporária `temp` e a pasta home,
    /// se há uma. Os caminhos ficam sem symlinks, como o sandbox os compara.
    #[cfg(test)]
    pub fn new(root: &Path, temp: &Path, home: Option<&Path>) -> Self {
        Self::for_roots(std::slice::from_ref(&root), temp, home)
    }

    /// Como [`Policy::new`], com a escrita em cada uma das raízes, como os membros de um
    /// workspace virtual (K33), cada uma com o git dela protegido.
    pub fn for_roots(roots: &[&Path], temp: &Path, home: Option<&Path>) -> Self {
        let mut policy = Self {
            writable: vec![real(temp)],
            protected: Vec::new(),
        };
        for root in roots {
            policy.allow_root(&real(root));
        }
        if let Some(home) = home {
            policy.allow_caches(&real(home));
        }
        policy
    }

    /// Libera a escrita na raiz e no git real dela, com a config, os hooks e os attributes do git
    /// protegidos.
    fn allow_root(&mut self, root: &Path) {
        self.writable.push(root.to_path_buf());
        self.protected
            .extend(git_patterns(&format!("{}/(.*/)?\\.git", escaped(root))));
        let dot_git = root.join(".git");
        if dot_git.is_dir() {
            self.protect_git_dir(&dot_git);
        }
        for git_dir in linked_git_dirs(root) {
            self.protected.extend(git_patterns(&escaped(&git_dir)));
            self.protect_git_dir(&git_dir);
            self.writable.push(git_dir);
        }
    }

    /// Protege, num diretório git, o que as expressões por nome não alcançam: os diretórios dos
    /// submódulos guardados nele, que uma renomeação trocaria, e o alvo dos arquivos protegidos
    /// que são symlinks.
    fn protect_git_dir(&mut self, git_dir: &Path) {
        for module in modules(git_dir) {
            self.protected.push(exactly(&module, "(/info)?"));
        }
        for (name, below) in GIT_FILES {
            if let Some(target) = symlink_target(&git_dir.join(name)) {
                self.protected.push(exactly(&target, below));
            }
        }
    }

    /// Libera os caches de pacote da pasta home, sem o código dos gerenciadores guardado neles, e
    /// protege a config global do git.
    fn allow_caches(&mut self, home: &Path) {
        self.writable
            .extend(CACHES.iter().map(|cache| home.join(cache)));
        let prefix = escaped(home);
        self.protected.extend(
            PACKAGE_MANAGER_CODE
                .iter()
                .map(|code| format!("^{prefix}/{code}$")),
        );
        for (name, below) in GLOBAL_GIT_CONFIG {
            let config = home.join(name);
            self.protected.push(exactly(&config, below));
            if let Some(target) = symlink_target(&config) {
                self.protected.push(exactly(&target, below));
            }
        }
    }

    /// O programa e os argumentos que rodam `program` com `args` dentro do sandbox, nesta
    /// plataforma.
    pub fn wrap<'a>(
        &self,
        platform: &str,
        program: &'a OsStr,
        args: impl IntoIterator<Item = &'a OsStr>,
    ) -> Result<(OsString, Vec<OsString>), SandboxError> {
        if platform != "macos" {
            return Err(SandboxError::UnsupportedPlatform(platform.to_owned()));
        }
        if !Path::new(SANDBOX_EXEC).is_file() {
            return Err(SandboxError::Missing);
        }
        let mut wrapped = vec![OsString::from("-p"), OsString::from(self.profile())];
        for (index, path) in self.writable.iter().enumerate() {
            wrapped.push(OsString::from("-D"));
            let mut definition = OsString::from(format!("WRITABLE_{index}="));
            definition.push(path);
            wrapped.push(definition);
        }
        for (index, pattern) in self.protected.iter().enumerate() {
            wrapped.push(OsString::from("-D"));
            wrapped.push(OsString::from(format!("PROTECTED_{index}={pattern}")));
        }
        wrapped.push(program.to_owned());
        wrapped.extend(args.into_iter().map(OsStr::to_owned));
        Ok((OsString::from(SANDBOX_EXEC), wrapped))
    }

    /// O perfil: a base, a escrita nas pastas liberadas e, por último, a recusa nos caminhos
    /// protegidos, que vence as regras de antes. Os caminhos vão como parâmetros, sem passar pela
    /// sintaxe do perfil.
    fn profile(&self) -> String {
        let mut profile = BASE.to_owned();
        profile.push_str("\n; Escreve só nas pastas liberadas.\n(allow file-write*");
        for index in 0..self.writable.len() {
            let _ = write!(profile, "\n  (subpath (param \"WRITABLE_{index}\"))");
        }
        profile.push_str(
            ")\n\n; A config, os hooks e os attributes do git, os ponteiros até eles e o código dos \
             gerenciadores de pacote ficam só leitura.\n",
        );
        profile.push_str("(deny file-write*");
        for index in 0..self.protected.len() {
            let _ = write!(profile, "\n  (regex (param \"PROTECTED_{index}\"))");
        }
        profile.push_str(")\n");
        profile
    }
}

/// O caminho sem symlinks; um caminho que ainda não existe fica como está.
fn real(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// O caminho como expressão regular do perfil que casa só com ele.
fn escaped(path: &Path) -> String {
    let mut escaped = String::new();
    for character in path.to_string_lossy().chars() {
        if r"\.[]()*+?{}|^$".contains(character) {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

/// O caminho como expressão do perfil que casa só com ele, seguido de `below`.
fn exactly(path: &Path, below: &str) -> String {
    format!("^{}{below}$", escaped(path))
}

/// As expressões de um diretório git, dado como expressão: os arquivos protegidos e as entradas
/// de diretório no caminho até eles, a começar pelo próprio diretório.
fn git_patterns(git_dir: &str) -> [String; 2] {
    [
        format!("^{git_dir}/{GIT_PROTECTED}$"),
        format!("^{git_dir}{GIT_ENTRIES}$"),
    ]
}

/// Para onde o caminho leva quando um symlink nele aponta para outro lugar. O sandbox compara o
/// caminho já resolvido, e a escrita pelo symlink cai no alvo.
fn symlink_target(path: &Path) -> Option<PathBuf> {
    fs::canonicalize(path).ok().filter(|target| target != path)
}

/// Os diretórios dos submódulos guardados em `git_dir/modules`: o de cada submódulo, os do
/// caminho até ele quando o nome tem mais de um trecho, e os dos submódulos guardados nele.
fn modules(git_dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![git_dir.join("modules")];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let path = entry.path();
            pending.push(if path.join("HEAD").is_file() {
                path.join("modules")
            } else {
                path.clone()
            });
            found.push(path);
        }
    }
    found
}

/// O git real de um checkout cujo `.git` é um arquivo, quando fica fora do checkout e confirma
/// que é dele: o de uma worktree aponta de volta para o `.git` do checkout e vem com o diretório
/// comum a todas as worktrees do repositório; o de um submódulo tem o checkout como
/// `core.worktree`. Um ponteiro sem essa confirmação não libera nada.
fn linked_git_dirs(root: &Path) -> Vec<PathBuf> {
    let dot_git = root.join(".git");
    let Some(git_dir) = pointed(&dot_git, "gitdir:", root) else {
        return Vec::new();
    };
    let mut dirs = Vec::new();
    if pointed(&git_dir.join("gitdir"), "", &git_dir) == Some(real(&dot_git)) {
        let common = git_dir
            .parent()
            .filter(|parent| parent.ends_with("worktrees"))
            .and_then(Path::parent);
        dirs.extend(common.map(Path::to_path_buf));
        dirs.push(git_dir);
    } else if configured_worktree(&git_dir).as_deref() == Some(root) {
        dirs.push(git_dir);
    }
    dirs.retain(|dir| !dir.starts_with(root));
    dirs
}

/// O `core.worktree` da config de um diretório git, que é como o git de um submódulo aponta o
/// checkout dele.
fn configured_worktree(git_dir: &Path) -> Option<PathBuf> {
    let config = fs::read_to_string(git_dir.join("config")).ok()?;
    let mut in_core = false;
    config.lines().map(str::trim).find_map(|line| {
        if line.starts_with('[') {
            in_core = line.eq_ignore_ascii_case("[core]");
            return None;
        }
        let (key, value) = line.split_once('=')?;
        (in_core && key.trim().eq_ignore_ascii_case("worktree"))
            .then(|| real(&git_dir.join(value.trim())))
    })
}

/// O diretório que um arquivo de ponteiro do git aponta, relativo a `base`.
fn pointed(file: &Path, prefix: &str, base: &Path) -> Option<PathBuf> {
    let content = fs::read_to_string(file).ok()?;
    let target = content.trim().strip_prefix(prefix)?.trim();
    (!target.is_empty()).then(|| real(&base.join(target)))
}

#[cfg(test)]
#[path = "sandbox_tests.rs"]
mod tests;
