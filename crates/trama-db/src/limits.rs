//! Limites de uso: o turno em `waiting`, a retomada automática e os turnos prontos para voltar.
//!
//! O banco guarda o estado `waiting` e o horário de volta. O agendador que retoma o turno na hora
//! certa e a configuração da retomada automática entram com o runtime (D17).

use trama_core::{MutationVersion, Timestamp, TokenUsage, Turn, TurnId, TurnState};

use crate::turns::{TURN_COLUMNS, advance_in, load_open_turn, load_turn, read_turn, write_reply};
use crate::{Db, DbError, TurnReply};

impl Db {
    /// Registra que o provider avisou o fim de um limite de uso no turno.
    ///
    /// Com horário de volta e `auto_resume` ligado, o turno vai para `waiting` até esse horário e
    /// continua aberto. Sem horário, vai para `failed` com `rate_limited`. Com `auto_resume`
    /// desligado, vai para `failed` com `rate_limited` e o horário de volta gravado. A
    /// configuração da retomada automática fica com o runtime, que passa o valor dela (D17).
    pub fn hit_usage_limit(
        &mut self,
        turn: TurnId,
        resume_at: Option<Timestamp>,
        auto_resume: bool,
        message: &str,
        expected: MutationVersion,
    ) -> Result<Turn, DbError> {
        self.write(|tx, clock| {
            let next = TurnState::after_usage_limit(resume_at, auto_resume, message.to_owned());
            advance_in(tx, turn, &next, None, expected, clock.now())
        })
    }

    /// Põe o turno em `waiting` até `resume_at` com a resposta da tentativa e o uso até aqui, numa
    /// transação só, como [`Db::close_turn`] faz no fim do turno. É o que o runtime grava quando
    /// a retomada automática espera um limite de uso (D17). Sem `usage`, o uso gravado fica.
    pub fn pause_turn(
        &mut self,
        turn: TurnId,
        reply: Option<TurnReply>,
        resume_at: Timestamp,
        usage: Option<TokenUsage>,
        expected: MutationVersion,
    ) -> Result<Turn, DbError> {
        let reply = reply.map(|reply| self.redacted_reply(reply));
        self.write(|tx, clock| {
            let now = clock.now();
            let current = load_open_turn(tx, turn)?;
            if let Some(reply) = reply {
                write_reply(tx, &current, reply, now)?;
            }
            let waiting = TurnState::Waiting { resume_at };
            advance_in(tx, turn, &waiting, usage, expected, now)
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
