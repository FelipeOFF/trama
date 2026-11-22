//! Duas instâncias do Trama, cada uma com o seu banco e o seu diretório, editam a mesma árvore ao
//! mesmo tempo, trocam pacotes de mudanças nos dois sentidos e convergem para o mesmo disco.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

fn write(root: &Path, relative: &str, body: impl AsRef<[u8]>) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

/// O caminho canônico de `name` dentro do diretório temporário do teste, sem criar nada.
fn path(env: &common::Env, name: &str) -> PathBuf {
    fs::canonicalize(env.dir.path()).unwrap().join(name)
}

/// O marcador do checkout, a identidade local de cada diretório, que nunca entra na árvore.
const MARKER: &str = ".trama/checkout.local.json";

/// O disco abaixo de `root`, sem seguir links e sem o marcador: por caminho, os bytes do arquivo
/// ou o alvo do link.
fn disk(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn visit(root: &Path, dir: &Path, found: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let metadata = fs::symlink_metadata(&path).unwrap();
            let bytes = if metadata.is_dir() {
                visit(root, &path, found);
                continue;
            } else if metadata.is_symlink() {
                fs::read_link(&path)
                    .unwrap()
                    .into_os_string()
                    .into_encoded_bytes()
            } else {
                fs::read(&path).unwrap()
            };
            let relative = path.strip_prefix(root).unwrap().to_str().unwrap();
            if relative != MARKER {
                found.insert(relative.to_owned(), bytes);
            }
        }
    }
    let mut found = BTreeMap::new();
    visit(root, root, &mut found);
    found
}

#[test]
fn two_instances_editing_concurrently_exchange_packages_both_ways_and_end_with_equal_disks() {
    // A instância A tem a árvore no workspace dela.
    let mut a = common::env();
    let a_root = a.opened.checkout.root.clone();
    write(&a_root, "notas.txt", "linha 1\nlinha 2\nlinha 3\n");
    write(&a_root, "apagar.txt", "conteúdo\n");
    write(&a_root, "src/lib.rs", "// lib\n");
    let main = a.db.sync_checkout(a.opened.checkout.id).unwrap().timeline;
    // A instância B recebe a árvore e monta a linha do tempo num diretório dela.
    let mut b = common::env();
    let everything = a.db.export_changes(main.id, None).unwrap();
    b.db.import_changes(b.opened.checkout.id, &everything)
        .unwrap();
    let b_checkout = b.db.mount_timeline(main.id, &path(&b, "copia")).unwrap();
    let b_root = b_checkout.root.clone();

    // Edições concorrentes, cada uma no seu disco.
    write(&a_root, "notas.txt", "linha 1 de A\nlinha 2\nlinha 3\n");
    write(&b_root, "notas.txt", "linha 1\nlinha 2\nlinha 3 de B\n");
    fs::remove_file(a_root.join("apagar.txt")).unwrap();
    write(&b_root, "apagar.txt", "conteúdo editado em B\n");
    write(&a_root, "novo.txt", "criado em A\n");
    write(&b_root, "novo.txt", "criado em B\n");
    write(&b_root, "imagem.bin", [0xff, 0x00, 0x10]);
    a.db.sync_checkout(a.opened.checkout.id).unwrap();
    b.db.sync_checkout(b_checkout.id).unwrap();

    // Cada lado exporta o que o outro não tem, antes de receber nada, e importa o do outro.
    let a_has = a.db.tree_heads(main.tree_id).unwrap();
    let b_has = b.db.tree_heads(main.tree_id).unwrap();
    let to_b = a.db.export_changes(main.id, Some(&b_has)).unwrap();
    let to_a = b.db.export_changes(main.id, Some(&a_has)).unwrap();
    b.db.import_changes(b.opened.checkout.id, &to_b).unwrap();
    a.db.import_changes(a.opened.checkout.id, &to_a).unwrap();
    let a_synced = a.db.sync_checkout(a.opened.checkout.id).unwrap();
    let b_synced = b.db.sync_checkout(b_checkout.id).unwrap();

    assert_eq!(a_synced.warnings, []);
    assert_eq!(b_synced.warnings, []);
    let (a_disk, b_disk) = (disk(&a_root), disk(&b_root));
    assert_eq!(a_disk, b_disk);
    assert_eq!(
        a.db.timeline_files(main.id).unwrap(),
        b.db.timeline_files(main.id).unwrap()
    );
    // O texto editado dos dois lados junta as duas edições.
    assert_eq!(
        a_disk["notas.txt"],
        b"linha 1 de A\nlinha 2\nlinha 3 de B\n"
    );
    // A edição vence a exclusão concorrente.
    assert_eq!(a_disk["apagar.txt"], "conteúdo editado em B\n".as_bytes());
    // Os dois arquivos criados no mesmo caminho ficam, um deles com o sufixo de conflito.
    let suffixed: Vec<&String> = a_disk
        .keys()
        .filter(|path| path.starts_with("novo (conflito ") && path.ends_with(").txt"))
        .collect();
    assert_eq!(suffixed.len(), 1, "{:?}", a_disk.keys());
    let created: BTreeSet<&[u8]> = [&a_disk["novo.txt"], &a_disk[suffixed[0]]]
        .into_iter()
        .map(Vec::as_slice)
        .collect();
    assert_eq!(
        created,
        BTreeSet::from([&b"criado em A\n"[..], &b"criado em B\n"[..]])
    );
    // O binário viajou como blob.
    assert_eq!(a_disk["imagem.bin"], [0xff, 0x00, 0x10]);
    assert_eq!(a_disk["src/lib.rs"], b"// lib\n");
}
