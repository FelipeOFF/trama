//! O `trama workspace create`: cria um workspace virtual com os membros dados (#131, K32).

use std::io::{self, Write};
use std::path::PathBuf;

use crate::args::{WorkspaceArgs, WorkspaceCommand};
use crate::extensions::{self, OpenError};
use crate::output;

/// Roda o comando e devolve o código de saída do processo.
pub async fn run(args: WorkspaceArgs) -> u8 {
    let WorkspaceCommand::Create { name, members } = args.command;
    match create(&name, &members).await {
        Ok(()) => output::COMPLETED,
        Err(error) => {
            let _ = writeln!(io::stderr(), "erro: {error}");
            output::FAILED
        }
    }
}

/// Um membro pedido na linha de comando, `apelido=caminho`, com o caminho relativo ao diretório
/// atual. O apelido segue o mesmo padrão do schema de `workspace.members`: sem ele, o arquivo de
/// settings fica fora do schema e o workspace não abre.
pub fn member(text: &str) -> Result<(String, PathBuf), String> {
    let (alias, path) = text
        .split_once('=')
        .filter(|(alias, path)| !alias.is_empty() && !path.is_empty())
        .ok_or_else(|| format!("`{text}` não é `apelido=caminho`"))?;
    if !alias.chars().enumerate().all(|(index, c)| {
        matches!(c, 'A'..='Z' | 'a'..='z' | '0'..='9' | '_' | '.' | '-')
            && (index > 0 || c != '.' && c != '-')
    }) {
        return Err(format!(
            "o apelido `{alias}` só tem letras, dígitos, `_`, `.` e `-`, sem começar por `.` nem \
             por `-`"
        ));
    }
    let path = std::path::absolute(path).map_err(|error| format!("`{path}`: {error}"))?;
    Ok((alias.to_owned(), path))
}

async fn create(name: &str, members: &[(String, PathBuf)]) -> Result<(), OpenError> {
    let (runtime, _) = extensions::open().await?;
    let created = runtime.create_virtual_workspace(name, members).await?;
    extensions::warn(&created.warnings);
    let workspace = &created.opened.workspace;
    let listed = runtime.members(workspace.id).await?;
    let mut out = io::stdout().lock();
    let _ = writeln!(
        out,
        "workspace virtual: {} ({})",
        workspace.name, workspace.id
    );
    let _ = writeln!(out, "settings: {}", created.settings.display());
    for member in listed {
        let _ = writeln!(out, "membro: {} → {}", member.alias, member.root.display());
    }
    Ok(())
}

#[cfg(test)]
#[path = "workspace_tests.rs"]
mod tests;
