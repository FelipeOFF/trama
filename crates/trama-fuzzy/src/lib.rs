//! A busca fuzzy de caminhos do Trama (J30, J32), sem o runtime, o banco nem os providers, para o
//! `trama-remote` usar a mesma busca no checkout de um ambiente remoto.
//!
//! [`score`] mede quanto um caminho casa com uma consulta, com as letras da consulta em ordem no
//! caminho, como o `fuzzy` do Zed que a referência usa: as letras no começo de um componente, depois
//! de `_`, `-`, `.` e dos outros separadores ou numa maiúscula do camelCase valem mais, as letras
//! seguidas valem mais que as espalhadas, e um buraco entre elas custa. Não há a prioridade dos
//! recentes da referência, porque o CLI não tem histórico de arquivos abertos (derivada).
//! [`rank`] ordena os caminhos que casam, com o caminho mais curto na frente no empate.
//!
//! O [`PathIndex`] guarda os caminhos dos arquivos de um checkout que o `.gitignore` não ignora,
//! e o [`PathIndex::lookup`] resolve o `@x` de um prompt: um caminho exato, ou o final de caminho
//! de um arquivo só, acha o arquivo, e o final de vários dá os cinco melhores pela ordem do fuzzy.

mod index;
mod score;

pub use index::{CANDIDATES, Lookup, PathIndex};
pub use score::{Match, rank, score};
