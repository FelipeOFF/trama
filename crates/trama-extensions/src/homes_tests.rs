use std::path::PathBuf;

use super::*;

fn homes() -> Homes {
    Homes::new("/casa/ana")
}

#[test]
fn as_pastas_do_claude_code_saem_do_home() {
    let homes = homes();

    assert_eq!(homes.home(), PathBuf::from("/casa/ana"));
    assert_eq!(homes.claude_dir(), PathBuf::from("/casa/ana/.claude"));
    assert_eq!(
        homes.claude_settings(),
        PathBuf::from("/casa/ana/.claude/settings.json")
    );
    assert_eq!(homes.claude_json(), PathBuf::from("/casa/ana/.claude.json"));
    assert_eq!(
        homes.claude_plugins(),
        PathBuf::from("/casa/ana/.claude/plugins")
    );
}

#[test]
fn as_pastas_pessoais_de_skills_saem_do_home() {
    let homes = homes();

    assert_eq!(
        homes.claude_skills(),
        PathBuf::from("/casa/ana/.claude/skills")
    );
    assert_eq!(
        homes.agents_skills(),
        PathBuf::from("/casa/ana/.agents/skills")
    );
}

#[test]
fn o_til_no_comeco_vira_o_home() {
    let homes = homes();

    assert_eq!(homes.expand("~"), PathBuf::from("/casa/ana"));
    assert_eq!(
        homes.expand("~/.agents/skills"),
        PathBuf::from("/casa/ana/.agents/skills")
    );
}

#[test]
fn outros_caminhos_voltam_como_estao() {
    let homes = homes();

    assert_eq!(
        homes.expand(".trama/skills"),
        PathBuf::from(".trama/skills")
    );
    assert_eq!(homes.expand("/opt/skills"), PathBuf::from("/opt/skills"));
    assert_eq!(homes.expand("~bia/skills"), PathBuf::from("~bia/skills"));
    assert_eq!(homes.expand("pasta/~/x"), PathBuf::from("pasta/~/x"));
}
