//! Limites de uso: o turno em `waiting`, a retomada automática e os turnos prontos para voltar.
//!
//! O banco guarda o estado `waiting`, o horário de volta e a configuração. O agendador que
//! retoma o turno na hora certa entra com o runtime.

use rusqlite::{OptionalExtension, params};
use trama_core::{MutationVersion, Turn, TurnId, TurnState};

use crate::turns::{TURN_COLUMNS, advance_in, load_turn, read_turn};
use crate::{Db, DbError};

const AUTO_RESUME: &str = "auto_resume";

fn auto_resume_in(conn: &rusqlite::Connection) -> Result<bool, DbError> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [AUTO_RESUME],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value.as_deref() != Some("false"))
}

impl Db {
    /// Se a retomada automática depois de um limite de uso está ligada. Vem ligada por padrão.
    pub fn auto_resume(&self) -> Result<bool, DbError> {
        auto_resume_in(&self.conn)
    }

    /// Liga ou desliga a retomada automática.
    pub fn set_auto_resume(&mut self, enabled: bool) -> Result<(), DbError> {
        self.write(|tx, _clock| {
            tx.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                params![AUTO_RESUME, if enabled { "true" } else { "false" }],
            )?;
            Ok(())
        })
    }

    /// Registra que o provider avisou o fim de um limite de uso no turno.
    ///
    /// Com horário de volta e retomada automática ligada, o turno vai para `waiting` até esse
    /// horário e continua aberto. Sem horário, vai para `failed` com `rate_limited`. Com a
    /// retomada desligada, vai para `failed` com `rate_limited` e o horário de volta gravado.
    pub fn hit_usage_limit(
        &mut self,
        turn: TurnId,
        resume_at: Option<trama_core::Timestamp>,
        message: &str,
        expected: MutationVersion,
    ) -> Result<Turn, DbError> {
        self.write(|tx, clock| {
            // A configuração é lida na mesma transação que grava a decisão.
            let auto_resume = auto_resume_in(tx)?;
            let next = TurnState::after_usage_limit(resume_at, auto_resume, message.to_owned());
            advance_in(tx, turn, &next, None, expected, clock.now())
        })
    }

    /// Retoma um turno em `waiting`: ele volta a `streaming`.
    pub fn resume_turn(
        &mut self,
        turn: TurnId,
        expected: MutationVersion,
    ) -> Result<Turn, DbError> {
        self.write(|tx, clock| {
            if !matches!(load_turn(tx, turn)?.state, TurnState::Waiting { .. }) {
                return Err(DbError::NotWaiting {
                    turn: turn.to_string(),
                });
            }
            advance_in(tx, turn, &TurnState::Streaming, None, expected, clock.now())
        })
    }

    /// Os turnos em `waiting` cujo horário de volta já passou, prontos para retomar na hora.
    ///
    /// Ao reabrir o app, o runtime pergunta isto ao banco e retoma cada um.
    pub fn turns_ready_to_resume(&self) -> Result<Vec<Turn>, DbError> {
        let now = self.now();
        let mut statement = self.conn.prepare(&format!(
            "SELECT {TURN_COLUMNS} FROM turns
             WHERE state = 'waiting' AND resume_at <= ?1
             ORDER BY resume_at, started_at"
        ))?;
        let rows = statement.query_map([now.as_millis()], read_turn)?;
        rows.map(|row| row?.into_turn()).collect()
    }
}
