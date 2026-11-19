//! O sandbox do terminal (H13): ligado, cada comando roda pelo `sandbox-exec` do macOS com um
//! perfil escrito pelo Trama. O comando lê o disco inteiro e usa a rede livre, mas só escreve no
//! checkout, na pasta temporária dos comandos e nos caches de pacote; a config, os hooks e os
//! attributes do git ficam só leitura, inclusive os do git real de um checkout que é worktree, que
//! fica gravável para o commit funcionar.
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
/// compilar dependências.
const CACHES: [&str; 13] = [
    "Library/Caches",
    ".cache",
    ".cargo/registry",
    ".cargo/git",
    ".npm",
    "Library/pnpm",
    ".yarn/berry",
    ".bun/install/cache",
    "go/pkg/mod",
    ".gradle/caches",
    ".m2/repository",
    ".pub-cache",
    ".cocoapods",
];

/// Os arquivos de um diretório git que um comando no sandbox não altera, porque o git os segue
/// depois fora do sandbox: a config, os hooks e os attributes, também os das worktrees e dos
/// submódulos guardados nele.
const GIT_PROTECTED: &str =
    r"((modules/.+|worktrees/[^/]+)/)?(config|config\.worktree|info/attributes|hooks(/.*)?)";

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
    /// checkout que é worktree.
    writable: Vec<PathBuf>,
    /// As expressões regulares dos caminhos que ficam só leitura dentro delas.
    protected: Vec<String>,
}

impl Policy {
    /// A política de um comando no checkout `root`, com a pasta temporária `temp` e a pasta home,
    /// se há uma. Os caminhos ficam sem symlinks, como o sandbox os compara.
    pub fn new(root: &Path, temp: &Path, home: Option<&Path>) -> Self {
        let root = real(root);
        let mut writable = vec![root.clone(), real(temp)];
        let mut protected = vec![format!("^{}/(.*/)?\\.git/{GIT_PROTECTED}$", escaped(&root))];
        for git_dir in linked_git_dirs(&root) {
            protected.push(format!("^{}/{GIT_PROTECTED}$", escaped(&git_dir)));
            writable.push(git_dir);
        }
        if let Some(home) = home {
            let home = real(home);
            writable.extend(CACHES.iter().map(|cache| home.join(cache)));
            protected.push(format!("^{}$", escaped(&home.join(".gitconfig"))));
            protected.push(format!("^{}(/.*)?$", escaped(&home.join(".config/git"))));
        }
        Self {
            writable,
            protected,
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
        profile.push_str(")\n\n; A config, os hooks e os attributes do git ficam só leitura.\n");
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

/// O git real de um checkout que é worktree: o diretório que o arquivo `.git` aponta e o comum
/// a todas as worktrees do repositório, quando ficam fora do checkout.
fn linked_git_dirs(root: &Path) -> Vec<PathBuf> {
    let Some(git_dir) = pointed(&root.join(".git"), "gitdir:", root) else {
        return Vec::new();
    };
    let mut dirs = vec![git_dir.clone()];
    if let Some(common) = pointed(&git_dir.join("commondir"), "", &git_dir) {
        dirs.push(common);
    }
    dirs.retain(|dir| !dir.starts_with(root));
    dirs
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
