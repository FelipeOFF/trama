use std::time::Duration;

use super::*;

#[test]
fn o_prazo_aparece_em_segundos_quando_e_inteiro_e_senao_em_milissegundos() {
    assert_eq!(seconds(Duration::from_secs(30)), "30 s");
    assert_eq!(seconds(Duration::from_millis(400)), "400 ms");
    assert_eq!(seconds(Duration::from_millis(1500)), "1500 ms");
}
