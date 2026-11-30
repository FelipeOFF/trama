// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;
use tempfile::TempDir;

use super::*;

/// Um HOME e um projeto temporários.
struct Fixture {
    dir: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("home")).unwrap();
        fs::create_dir(dir.path().join("projeto")).unwrap();
        Self { dir }
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn project(&self) -> PathBuf {
        self.dir.path().join("projeto")
    }

    fn homes(&self) -> Homes {
        Homes::new(self.home())
    }

    /// Grava `text` no `SKILL.md` de `folder`, dentro de `skills`, e devolve o caminho dele.
    fn skill(skills: &Path, folder: &str, text: &str) -> PathBuf {
        let dir = skills.join(folder);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(SKILL_FILE);
        fs::write(&file, text).unwrap();
        file
    }

    fn agents(&self) -> PathBuf {
        self.home().join(".agents/skills")
    }

    fn claude(&self) -> PathBuf {
        self.home().join(".claude/skills")
    }

    /// O catálogo das pastas do padrão, com o projeto como única raiz.
    fn catalog(&self) -> Catalog {
        self.catalog_with(&DEFAULT_DIRECTORIES)
    }

    fn catalog_with(&self, entries: &[&str]) -> Catalog {
        let directories = SkillDirectory::all(Some(&self.homes()), entries);
        Catalog::load(&directories, &[&self.project()])
    }
}

fn names(catalog: &Catalog) -> Vec<(&str, SkillSource)> {
    catalog
        .skills()
        .iter()
        .map(|skill| (skill.name.as_str(), skill.source))
        .collect()
}

fn frontmatter(name: &str, description: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\n\nO corpo de {name}.\n")
}

#[test]
fn uma_skill_pessoal_entra_com_o_frontmatter_e_o_corpo() {
    let fixture = Fixture::new();
    let file = Fixture::skill(&fixture.agents(), "pdf", &frontmatter("pdf", "Lê PDFs"));

    let catalog = fixture.catalog();

    assert_eq!(
        catalog.skills(),
        [Skill {
            name: "pdf".to_owned(),
            description: "Lê PDFs".to_owned(),
            when_to_use: None,
            argument_hint: None,
            arguments: Vec::new(),
            user_invocable: true,
            model_invocable: true,
            hooks: None,
            action: None,
            body: "O corpo de pdf.".to_owned(),
            file: file.clone(),
            source: SkillSource::Personal,
        }]
    );
    assert_eq!(catalog.skills()[0].dir(), file.parent().unwrap());
    assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
}

#[test]
fn as_skills_pessoais_vem_do_agents_e_do_claude_e_as_do_projeto_das_tres_pastas() {
    let fixture = Fixture::new();
    let project = fixture.project();
    Fixture::skill(&fixture.agents(), "a", &frontmatter("a", "A"));
    Fixture::skill(&fixture.claude(), "b", &frontmatter("b", "B"));
    Fixture::skill(&project.join(".trama/skills"), "c", &frontmatter("c", "C"));
    Fixture::skill(&project.join(".agents/skills"), "d", &frontmatter("d", "D"));
    Fixture::skill(&project.join(".claude/skills"), "e", &frontmatter("e", "E"));

    let catalog = fixture.catalog();

    assert_eq!(
        names(&catalog),
        [
            ("a", SkillSource::Personal),
            ("b", SkillSource::Personal),
            ("c", SkillSource::Project),
            ("d", SkillSource::Project),
            ("e", SkillSource::Project),
        ]
    );
}

#[test]
fn o_nome_vem_da_pasta_e_a_descricao_da_primeira_linha_sem_o_frontmatter() {
    let fixture = Fixture::new();
    Fixture::skill(
        &fixture.agents(),
        "notas",
        "\n\n# Notas da reunião\n\nResume.\n",
    );

    let catalog = fixture.catalog();

    let skill = catalog.get("notas").unwrap();
    assert_eq!(skill.description, "# Notas da reunião");
    assert_eq!(skill.body, "# Notas da reunião\n\nResume.");
}

#[test]
fn o_nome_do_frontmatter_vence_o_da_pasta() {
    let fixture = Fixture::new();
    Fixture::skill(&fixture.agents(), "pasta", &frontmatter("revisa", "Revisa"));

    let catalog = fixture.catalog();

    assert_eq!(names(&catalog), [("revisa", SkillSource::Personal)]);
    assert_eq!(catalog.get("pasta"), None);
}

#[test]
fn a_skill_do_projeto_vence_a_pessoal_de_mesmo_nome() {
    let fixture = Fixture::new();
    Fixture::skill(&fixture.agents(), "pdf", &frontmatter("pdf", "Pessoal"));
    Fixture::skill(
        &fixture.project().join(".claude/skills"),
        "pdf",
        &frontmatter("pdf", "Do projeto"),
    );

    let catalog = fixture.catalog();

    assert_eq!(names(&catalog), [("pdf", SkillSource::Project)]);
    assert_eq!(catalog.get("pdf").unwrap().description, "Do projeto");
}

#[test]
fn dentro_de_cada_nivel_vale_a_ordem_da_lista() {
    let fixture = Fixture::new();
    let project = fixture.project();
    Fixture::skill(&fixture.agents(), "pdf", &frontmatter("pdf", "Do agents"));
    Fixture::skill(&fixture.claude(), "pdf", &frontmatter("pdf", "Do claude"));
    Fixture::skill(
        &project.join(".agents/skills"),
        "doc",
        &frontmatter("doc", "Do agents"),
    );
    Fixture::skill(
        &project.join(".trama/skills"),
        "doc",
        &frontmatter("doc", "Do trama"),
    );

    let catalog = fixture.catalog();
    assert_eq!(catalog.get("pdf").unwrap().description, "Do agents");
    assert_eq!(catalog.get("doc").unwrap().description, "Do trama");

    let reversed =
        fixture.catalog_with(&["~/.claude/skills", "~/.agents/skills", ".agents/skills"]);
    assert_eq!(reversed.get("pdf").unwrap().description, "Do claude");
    assert_eq!(reversed.get("doc").unwrap().description, "Do agents");
}

#[test]
fn numa_mesma_pasta_vale_a_ordem_dos_caminhos() {
    let fixture = Fixture::new();
    Fixture::skill(&fixture.agents(), "b", &frontmatter("pdf", "De b"));
    Fixture::skill(&fixture.agents(), "a/fundo", &frontmatter("pdf", "De a"));

    let catalog = fixture.catalog();

    assert_eq!(catalog.get("pdf").unwrap().description, "De a");
}

#[test]
fn a_busca_desce_ate_a_pasta_com_skill_md_e_nao_alem_dela() {
    let fixture = Fixture::new();
    Fixture::skill(
        &fixture.agents(),
        "grupo/pdf",
        &frontmatter("pdf", "Em grupo"),
    );
    Fixture::skill(&fixture.agents(), "doc", &frontmatter("doc", "Doc"));
    Fixture::skill(
        &fixture.agents(),
        "doc/interna",
        &frontmatter("interna", "Dentro"),
    );

    let catalog = fixture.catalog();

    assert_eq!(
        names(&catalog),
        [
            ("doc", SkillSource::Personal),
            ("pdf", SkillSource::Personal)
        ]
    );
}

#[cfg(unix)]
#[test]
fn a_mesma_pasta_real_achada_por_dois_caminhos_conta_uma_vez() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let file = Fixture::skill(&fixture.agents(), "pdf", &frontmatter("pdf", "PDF"));
    Fixture::skill(&fixture.agents(), "grupo/doc", &frontmatter("doc", "Doc"));
    fs::create_dir_all(fixture.claude()).unwrap();
    symlink(fixture.agents().join("pdf"), fixture.claude().join("pdf")).unwrap();
    symlink(
        fixture.agents().join("grupo"),
        fixture.claude().join("outro"),
    )
    .unwrap();

    let catalog = fixture.catalog();

    assert_eq!(
        names(&catalog),
        [
            ("doc", SkillSource::Personal),
            ("pdf", SkillSource::Personal)
        ]
    );
    assert_eq!(catalog.get("pdf").unwrap().file, file);
    assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
}

#[cfg(unix)]
#[test]
fn uma_skill_por_symlink_para_fora_das_pastas_entra() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let outside = fixture.dir.path().join("fora");
    Fixture::skill(&outside, "pdf", &frontmatter("pdf", "PDF"));
    fs::create_dir_all(fixture.agents()).unwrap();
    symlink(outside.join("pdf"), fixture.agents().join("pdf")).unwrap();

    let catalog = fixture.catalog();

    assert_eq!(
        catalog.get("pdf").unwrap().file,
        fixture.agents().join("pdf").join(SKILL_FILE)
    );
}

#[cfg(unix)]
#[test]
fn uma_pasta_do_projeto_por_symlink_para_fora_do_checkout_nao_entra() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    Fixture::skill(&fixture.agents(), "pdf", &frontmatter("pdf", "PDF"));
    fs::create_dir_all(fixture.project().join(".claude")).unwrap();
    symlink(fixture.agents(), fixture.project().join(".claude/skills")).unwrap();

    let catalog = fixture.catalog();

    // A pasta do projeto que aponta para fora do checkout não entra (H34); a pessoal entra pela
    // pasta dela.
    assert_eq!(names(&catalog), [("pdf", SkillSource::Personal)]);
}

#[cfg(unix)]
#[test]
fn uma_pasta_de_skill_do_projeto_por_symlink_para_fora_nao_entra() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let outside = fixture.dir.path().join("fora");
    Fixture::skill(&outside, "pdf", &frontmatter("pdf", "PDF"));
    let skills = fixture.project().join(".trama/skills");
    fs::create_dir_all(&skills).unwrap();
    symlink(outside.join("pdf"), skills.join("pdf")).unwrap();

    let catalog = fixture.catalog();

    assert_eq!(catalog, Catalog::default());
}

#[cfg(unix)]
#[test]
fn um_skill_md_do_projeto_por_symlink_para_um_arquivo_de_fora_nao_entra() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let outside = fixture.dir.path().join("fora");
    let file = Fixture::skill(&outside, "pdf", &frontmatter("pdf", "PDF"));
    let dir = fixture.project().join(".trama/skills/pdf");
    fs::create_dir_all(&dir).unwrap();
    symlink(&file, dir.join(SKILL_FILE)).unwrap();

    let catalog = fixture.catalog();

    assert_eq!(catalog, Catalog::default());
}

#[cfg(unix)]
#[test]
fn uma_skill_do_projeto_por_symlink_dentro_do_checkout_entra() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let real = fixture.project().join("reais");
    Fixture::skill(&real, "pdf", &frontmatter("pdf", "PDF"));
    fs::create_dir_all(fixture.project().join(".claude")).unwrap();
    symlink(&real, fixture.project().join(".claude/skills")).unwrap();

    let catalog = fixture.catalog();

    assert_eq!(names(&catalog), [("pdf", SkillSource::Project)]);
}

#[test]
fn um_yaml_invalido_carrega_a_skill_sem_campos_com_um_problema() {
    let fixture = Fixture::new();
    let file = Fixture::skill(
        &fixture.agents(),
        "revisa",
        "---\nname: outro\ndisable-model-invocation: true\nargument-hint: [a] [b]\n---\nRevisa o diff.\n",
    );

    let catalog = fixture.catalog();

    let skill = catalog.get("revisa").unwrap();
    assert_eq!(skill.description, "Revisa o diff.");
    assert!(skill.model_invocable);
    assert_eq!(catalog.problems().len(), 1);
    assert_eq!(catalog.problems()[0].path, file);
    assert!(
        catalog.problems()[0].to_string().starts_with(&format!(
            "{}: o frontmatter não é um YAML válido",
            file.display()
        )),
        "{}",
        catalog.problems()[0]
    );
}

#[test]
fn os_campos_do_frontmatter_chegam_a_skill() {
    let fixture = Fixture::new();
    Fixture::skill(
        &fixture.agents(),
        "revisa",
        "---\n\
         when_to_use: Antes do merge\n\
         user-invocable: false\n\
         disable-model-invocation: true\n\
         arguments: base alvo\n\
         argument-hint: <base> <alvo>\n\
         hooks:\n  Stop:\n    - hooks:\n        - type: command\n          command: ./fim.sh\n\
         ---\nRevisa.",
    );

    let catalog = fixture.catalog();

    let skill = catalog.get("revisa").unwrap();
    assert_eq!(skill.when_to_use.as_deref(), Some("Antes do merge"));
    assert!(!skill.user_invocable);
    assert!(!skill.model_invocable);
    assert_eq!(skill.arguments, ["base", "alvo"]);
    assert_eq!(skill.argument_hint.as_deref(), Some("<base> <alvo>"));
    assert_eq!(
        skill.hooks,
        Some(json!({ "Stop": [{ "hooks": [{ "type": "command", "command": "./fim.sh" }] }] }))
    );
    assert_eq!(skill.summary(), "Revisa. Antes do merge");
}

#[test]
fn um_nome_fora_da_regra_do_claude_code_carrega_com_um_problema() {
    let fixture = Fixture::new();
    Fixture::skill(&fixture.agents(), "Minha Skill", "Faz algo.");
    Fixture::skill(
        &fixture.agents(),
        "x",
        &frontmatter(&"a".repeat(65), "Longa"),
    );

    let catalog = fixture.catalog();

    assert!(catalog.get("Minha Skill").is_some());
    assert_eq!(catalog.problems().len(), 2, "{:?}", catalog.problems());
    assert!(
        catalog.problems()[0].message.contains("`Minha Skill`"),
        "{}",
        catalog.problems()[0]
    );
}

#[test]
fn um_skill_md_grande_demais_ou_que_nao_e_texto_fica_de_fora() {
    let fixture = Fixture::new();
    let large = Fixture::skill(
        &fixture.agents(),
        "grande",
        &"a".repeat(usize::try_from(MAX_SKILL_BYTES).unwrap() + 1),
    );
    let binary = fixture.agents().join("binario").join(SKILL_FILE);
    fs::create_dir_all(binary.parent().unwrap()).unwrap();
    fs::write(&binary, [0xff, 0xfe, 0x00]).unwrap();
    Fixture::skill(
        &fixture.agents(),
        "limite",
        &"b".repeat(usize::try_from(MAX_SKILL_BYTES).unwrap()),
    );

    let catalog = fixture.catalog();

    assert_eq!(names(&catalog), [("limite", SkillSource::Personal)]);
    let problems: Vec<&Path> = catalog
        .problems()
        .iter()
        .map(|problem| problem.path.as_path())
        .collect();
    assert_eq!(problems, [binary.as_path(), large.as_path()]);
}

#[cfg(unix)]
#[test]
fn uma_pasta_que_nao_pode_ser_lida_e_um_problema() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    Fixture::skill(&fixture.agents(), "pdf", &frontmatter("pdf", "PDF"));
    let locked = fixture.agents().join("trancada");
    fs::create_dir_all(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();

    let catalog = fixture.catalog();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();

    assert_eq!(names(&catalog), [("pdf", SkillSource::Personal)]);
    assert_eq!(catalog.problems().len(), 1, "{:?}", catalog.problems());
    assert_eq!(catalog.problems()[0].path, locked);
}

#[test]
fn a_busca_para_depois_do_limite_de_pastas() {
    let fixture = Fixture::new();
    for index in 0..MAX_DIRECTORIES {
        fs::create_dir_all(fixture.agents().join(format!("vazia-{index:04}"))).unwrap();
    }
    Fixture::skill(
        &fixture.agents(),
        "zz",
        &frontmatter("zz", "Depois do limite"),
    );

    let catalog = fixture.catalog();

    assert_eq!(catalog.skills(), []);
    assert_eq!(catalog.problems().len(), 1);
    assert_eq!(catalog.problems()[0].path, fixture.agents());
}

#[test]
fn a_setting_troca_as_pastas_e_uma_relativa_e_procurada_em_cada_raiz() {
    let fixture = Fixture::new();
    let repository = fixture.project().join("app");
    let own = fixture.dir.path().join("minhas");
    Fixture::skill(
        &fixture.agents(),
        "fora",
        &frontmatter("fora", "Fora da lista"),
    );
    Fixture::skill(&own, "pdf", &frontmatter("pdf", "Minha"));
    Fixture::skill(
        &fixture.project().join("skills"),
        "raiz",
        &frontmatter("raiz", "Na raiz"),
    );
    Fixture::skill(
        &repository.join("skills"),
        "app",
        &frontmatter("app", "No app"),
    );
    let directories =
        SkillDirectory::all(Some(&fixture.homes()), &["skills", own.to_str().unwrap()]);

    let catalog = Catalog::load(
        &directories,
        &[&fixture.project(), &repository, &fixture.project()],
    );

    assert_eq!(
        names(&catalog),
        [
            ("app", SkillSource::Project),
            ("pdf", SkillSource::Personal),
            ("raiz", SkillSource::Project),
        ]
    );
}

#[test]
fn sem_home_as_pastas_com_til_ficam_de_fora() {
    assert_eq!(SkillDirectory::parse(None, "~/.agents/skills"), None);
    assert_eq!(SkillDirectory::parse(None, "~"), None);
    assert_eq!(
        SkillDirectory::parse(None, ".agents/skills"),
        Some(SkillDirectory::Project(PathBuf::from(".agents/skills")))
    );
    assert_eq!(
        SkillDirectory::parse(None, "/opt/skills"),
        Some(SkillDirectory::Personal(PathBuf::from("/opt/skills")))
    );
    assert_eq!(
        SkillDirectory::parse(Some(&Homes::new("/casa/ana")), "~"),
        Some(SkillDirectory::Personal(PathBuf::from("/casa/ana")))
    );
}

#[test]
fn uma_pasta_de_skills_que_nao_existe_nao_tem_skills_nem_problema() {
    let fixture = Fixture::new();

    let catalog = fixture.catalog();

    assert_eq!(catalog, Catalog::default());
}

#[test]
fn as_origens_tem_o_nome_que_o_modelo_le() {
    assert_eq!(SkillSource::Personal.as_str(), "personal");
    assert_eq!(SkillSource::Project.as_str(), "project");
}

#[test]
fn the_land_skills_are_the_ones_marked_with_trama_action_land() {
    let fixture = Fixture::new();
    let marked = "---\nname: ship\ndescription: Ships the changes\nmetadata:\n  trama-action: land\n---\nShip.\n";
    Fixture::skill(&fixture.project().join(".trama/skills"), "ship", marked);
    Fixture::skill(&fixture.agents(), "pdf", &frontmatter("pdf", "Lê PDFs"));

    let catalog = fixture.catalog();

    let land: Vec<&str> = catalog
        .land_skills()
        .map(|skill| skill.name.as_str())
        .collect();
    assert_eq!(land, ["ship"]);
    assert_eq!(catalog.get("ship").unwrap().action, Some(SkillAction::Land));
}

#[test]
fn trama_ships_its_own_land_skill() {
    let skill = builtin_land_skill();

    assert_eq!(skill.name, BUILTIN_LAND_SKILL);
    assert_eq!(skill.source, SkillSource::Builtin);
    assert_eq!(skill.action, Some(SkillAction::Land));
    assert_eq!(SkillSource::Builtin.as_str(), "builtin");
    for step in [
        "commit",
        "push",
        "pull request",
        "CI",
        "merge_checkout",
        "<land-result",
    ] {
        assert!(
            skill.body.contains(step),
            "the built-in skill misses {step}"
        );
    }
}

#[test]
fn the_built_in_skill_lands_only_once_the_pull_request_is_merged_into_the_target() {
    let body = builtin_land_skill().body;

    for step in [
        "gh pr merge",
        "`landed` only when the change is on the target",
        "the commit of the target",
        "CI failed",
        "conflict",
        "the pull request was refused",
    ] {
        assert!(body.contains(step), "the built-in skill misses {step:?}");
    }
    assert!(
        !body.contains("Do not merge the pull request yourself"),
        "the skill merges the pull request itself (L60)"
    );
}

#[test]
fn a_built_in_skill_joins_the_catalog_in_name_order_and_takes_the_place_of_its_name() {
    let fixture = Fixture::new();
    let skills = fixture.project().join(".trama/skills");
    Fixture::skill(&skills, "zebra", "---\ndescription: Zebra.\n---\nBody");
    Fixture::skill(
        &skills,
        "guide",
        "---\ndescription: The project's guide.\n---\nOld",
    );
    let mut catalog = Catalog::load(
        &[SkillDirectory::Project(PathBuf::from(".trama/skills"))],
        &[fixture.project().as_path()],
    );

    catalog.add_builtin(builtin_skill(
        "guide",
        "---\ndescription: How to use the app.\nuser-invocable: false\n---\nNew",
    ));

    let names: Vec<&str> = catalog
        .skills()
        .iter()
        .map(|skill| skill.name.as_str())
        .collect();
    assert_eq!(names, ["guide", "zebra"]);
    let guide = catalog.get("guide").unwrap();
    assert_eq!(guide.source, SkillSource::Builtin);
    assert_eq!(guide.body, "New");
    assert!(guide.model_invocable);
    assert!(!guide.user_invocable);
    let listing = catalog.listing(10_000, &HashMap::new()).unwrap();
    assert!(listing.contains(
        "<name>guide</name>\n<description>How to use the app.</description>\n<source>builtin</source>"
    ));
}
