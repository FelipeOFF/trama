//! O askpass da senha de um ambiente (J07): o `ssh` da conexão mestra chama o próprio `trama`
//! como `SSH_ASKPASS`, com `SSH_ASKPASS_REQUIRE=force` e o nome do ambiente em
//! `TRAMA_ASKPASS_ENVIRONMENT`, e este modo escondido devolve no stdout a senha decifrada das
//! credenciais da instância. A senha não passa por argumento nem por arquivo, e o stderr só diz
//! por que ela faltou.

use std::ffi::OsStr;
use std::io::{self, Write};
use std::process::ExitCode;

use trama_runtime::Instance;
use trama_runtime::environments::stored_password;

/// Devolve a senha do ambiente no stdout e o código de saída.
pub fn run(name: &OsStr) -> ExitCode {
    let name = name.to_string_lossy();
    match Instance::from_env().and_then(|instance| stored_password(&instance, &name)) {
        Ok(password) => {
            let mut out = io::stdout().lock();
            if writeln!(out, "{password}")
                .and_then(|()| out.flush())
                .is_ok()
            {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(error) => {
            let _ = writeln!(io::stderr(), "erro: {error}");
            ExitCode::FAILURE
        }
    }
}
