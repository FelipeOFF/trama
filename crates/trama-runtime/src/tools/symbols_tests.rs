// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use super::*;

/// Os símbolos como `(profundidade, rótulo, primeira linha, última linha)`.
fn outline(file: &str, text: &str) -> Vec<(usize, String, usize, usize)> {
    symbols(Path::new(file), text)
        .into_iter()
        .map(|symbol| (symbol.depth, symbol.label, symbol.start, symbol.end))
        .collect()
}

fn entry(depth: usize, label: &str, start: usize, end: usize) -> (usize, String, usize, usize) {
    (depth, label.to_owned(), start, end)
}

#[test]
fn rust_items_nest_and_end_at_their_closing_brace() {
    let text = r##"//! Contas.
use std::fmt;

/// Uma conta.
pub struct Conta {
    saldo: i64,
}

pub(crate) struct Vazia;

impl<'a> fmt::Display for Conta where Conta: 'a {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let fechada = '}';
        write!(f, "{{ {} }}", self.saldo)
    }
}

pub const async fn soma(
    a: [u8; 4],
) -> u8 {
    let raw = r#"}"{"#;
    a[0] /* } */ + 1 // }
}

trait Nomeado {
    fn nome(&self) -> &str;
}

macro_rules! conta {
    () => {};
}

mod testes;
const LIMITE: u32 = 10;
"##;

    assert_eq!(
        outline("src/conta.rs", text),
        [
            entry(0, "struct Conta", 5, 7),
            entry(0, "struct Vazia", 9, 9),
            entry(0, "impl<'a> fmt::Display for Conta", 11, 16),
            entry(1, "fn fmt", 12, 15),
            entry(0, "fn soma", 18, 23),
            entry(0, "trait Nomeado", 25, 27),
            entry(1, "fn nome", 26, 26),
            entry(0, "macro_rules! conta", 29, 31),
            entry(0, "mod testes", 33, 33),
        ]
    );
}

#[test]
fn python_and_ruby_blocks_end_with_their_indentation() {
    let python = "import os\n\nclass Conta:\n    def __init__(\n        self,\n    ):\n        \
                  self.saldo = 0\n\n    async def soma(self, x):\n        return x\n\n\ndef \
                  livre():\n    pass\n";
    let ruby = "module Banco\n  class Conta\n    def soma(x)\n      x + 1\n    end\n  end\nend\n";

    assert_eq!(
        outline("conta.py", python),
        [
            entry(0, "class Conta", 3, 10),
            entry(1, "def __init__", 4, 7),
            entry(1, "def soma", 9, 10),
            entry(0, "def livre", 13, 14),
        ]
    );
    assert_eq!(
        outline("conta.rb", ruby),
        [
            entry(0, "module Banco", 1, 7),
            entry(1, "class Conta", 2, 6),
            entry(2, "def soma", 3, 5),
        ]
    );
}

#[test]
fn javascript_and_typescript_find_functions_classes_and_methods() {
    let text = "import x from 'y';\n\
                export default async function carregar({ id }) {\n\
                \x20 const url = `/contas/${id}`;\n\
                \x20 if (id) {\n\
                \x20   return fetch(url);\n\
                \x20 }\n\
                }\n\
                export class Conta extends Base {\n\
                \x20 static async saldo(a: number): Promise<number> {\n\
                \x20   return a;\n\
                \x20 }\n\
                }\n\
                export const soma = (a, b) => {\n\
                \x20 return a + b;\n\
                };\n\
                const dobro = a => a * 2;\n\
                export type Opcoes = {\n\
                \x20 nome: string;\n\
                };\n\
                interface Vazia {}\n\
                const total = calcular(1);\n";

    assert_eq!(
        outline("src/conta.ts", text),
        [
            entry(0, "function carregar", 2, 7),
            entry(0, "class Conta", 8, 12),
            entry(1, "saldo", 9, 11),
            entry(0, "const soma", 13, 15),
            entry(0, "const dobro", 16, 16),
            entry(0, "type Opcoes", 17, 19),
            entry(0, "interface Vazia", 20, 20),
        ]
    );
}

#[test]
fn go_functions_and_types_end_at_their_closing_brace() {
    let text = "package banco\n\ntype Conta struct {\n\tSaldo int\n}\n\n\
                func (c *Conta) Soma(x int) int {\n\treturn c.Saldo + x\n}\n\n\
                func Nova() *Conta {\n\treturn &Conta{}\n}\n";

    assert_eq!(
        outline("banco.go", text),
        [
            entry(0, "type Conta", 3, 5),
            entry(0, "func (c *Conta) Soma", 7, 9),
            entry(0, "func Nova", 11, 13),
        ]
    );
}

#[test]
fn c_like_languages_find_typed_functions_but_not_statements() {
    let java = "package banco;\n\npublic class Conta {\n    private int saldo;\n\n    \
                public static void main(String[] args) {\n        if (args.length > 0) {\n            \
                saldo(args);\n        } else if (true) {\n        }\n        \
                return;\n    }\n\n    abstract int abstrato(int x);\n}\n";
    let c = "#include <stdio.h>\n\nstatic int *soma(int a,\n                int b)\n{\n    \
             return a + b;\n}\n\nint prototipo(void);\n";
    let kotlin = "data class Conta(val saldo: Int)\n\nfun soma(a: Int): Int {\n    return a\n}\n";

    assert_eq!(
        outline("Conta.java", java),
        [entry(0, "class Conta", 3, 15), entry(1, "main", 6, 12)]
    );
    assert_eq!(outline("soma.c", c), [entry(0, "soma", 3, 7)]);
    assert_eq!(
        outline("conta.kt", kotlin),
        [entry(0, "class Conta", 1, 1), entry(0, "fun soma", 3, 5)]
    );
}

#[test]
fn markdown_sections_end_before_the_next_heading_of_their_level() {
    let text = "# Guia\n\nIntrodução.\n\n## Instalar\n\nRode:\n\n```sh\n# não é título\n```\n\n\
                ## Usar ##\n\nTexto.\n\n# Apêndice\n#sem-espaço\n";

    assert_eq!(
        outline("README.md", text),
        [
            entry(0, "# Guia", 1, 15),
            entry(1, "## Instalar", 5, 11),
            entry(1, "## Usar", 13, 15),
            entry(0, "# Apêndice", 17, 18),
        ]
    );
}

#[test]
fn a_file_of_an_unknown_language_has_no_symbols() {
    assert!(symbols(Path::new("notas.txt"), "fn soma() {}\n").is_empty());
    assert!(symbols(Path::new("Makefile"), "fn soma() {}\n").is_empty());
}

#[test]
fn the_enclosing_symbols_of_a_line_go_from_the_outermost_in() {
    let found = symbols(
        Path::new("a.rs"),
        "impl A {\n    fn b() {\n        1\n    }\n}\nfn c() {}\n",
    );

    let labels = |line| -> Vec<&str> {
        enclosing(&found, line)
            .into_iter()
            .map(|symbol| symbol.label.as_str())
            .collect()
    };

    assert_eq!(labels(3), ["impl A", "fn b"]);
    assert_eq!(labels(5), ["impl A"]);
    assert_eq!(labels(6), ["fn c"]);
    assert!(labels(7).is_empty());
}

#[test]
fn an_unclosed_block_ends_with_the_file() {
    assert_eq!(
        outline("a.rs", "fn aberta() {\n    1\n"),
        [entry(0, "fn aberta", 1, 2)]
    );
    assert_eq!(
        outline("a.py", "class A:\n    def b():\n        pass\nx = 1\n"),
        [entry(0, "class A", 1, 3), entry(1, "def b", 2, 3)]
    );
}

#[test]
fn escaped_newlines_keep_symbol_positions_aligned_with_source_lines() {
    let text = "fn first() {\n    let text = \"a\\\nb\";\n    marker();\n}\nfn second() {\n    marker();\n}\n";
    assert_eq!(
        outline("a.rs", text),
        [entry(0, "fn first", 1, 5), entry(0, "fn second", 6, 8)]
    );
    assert_eq!(
        outline("a.rs", "fn unfinished() {\n let x = \"ends with escape\\"),
        [entry(0, "fn unfinished", 1, 2)]
    );
}

#[test]
fn declarations_in_comments_and_strings_are_not_symbols() {
    let text = r###"/* outer
/* nested */
fn commented() {}
*/
fn real() {
    let sample = r##"
fn fake() {}
"##;
    marker();
}
"###;
    assert_eq!(outline("a.rs", text), [entry(0, "fn real", 5, 10)]);
    assert_eq!(
        outline(
            "a.rs",
            "fn raw() {\n let text = r\"\\\";\n}\nfn next() {}\n"
        ),
        [entry(0, "fn raw", 1, 3), entry(0, "fn next", 4, 4)]
    );
    assert_eq!(
        outline(
            "a.rs",
            "fn bytes() {\n let text = br#\"\"}\nfn fake() {}\n\"#;\n}\nfn next() {}\n"
        ),
        [entry(0, "fn bytes", 1, 5), entry(0, "fn next", 6, 6)]
    );
}

#[test]
fn javascript_regex_literals_do_not_close_the_enclosing_symbol() {
    let text = "function test(value) {\n  const pattern = /[}/]/;\n  const escaped = /\\/}/g;\n  const ratio = 8 / 2;\n  return /}/.test(value);\n}\n";
    assert_eq!(outline("a.js", text), [entry(0, "function test", 1, 6)]);
}

#[test]
fn division_and_jsx_do_not_start_regex_literals() {
    for body in [
        "return obj.return / y;",
        "return x++ / y;",
        "return x-- / y;",
        "return <div>Hello</div>;",
    ] {
        let source =
            format!("function first(obj, x, y) {{ {body} }}\nfunction next() {{ return 1; }}\n");
        assert_eq!(
            outline("a.jsx", &source),
            [
                entry(0, "function first", 1, 1),
                entry(0, "function next", 2, 2)
            ],
            "{source}"
        );
    }
}

#[test]
fn typescript_object_return_types_and_multiline_arrows_keep_their_bodies() {
    let text = "function make(): { value: number } {\n  return { value: 1 };\n}\nexport const load = (\n id: number,\n): { value: number } => {\n  return make();\n};\n";
    assert_eq!(
        outline("a.ts", text),
        [
            entry(0, "function make", 1, 3),
            entry(0, "const load", 4, 8)
        ]
    );
    assert_eq!(
        outline(
            "a.ts",
            "function choice(): { a: number } | { b: number } {\n return { a: 1 };\n}\n"
        ),
        [entry(0, "function choice", 1, 3)]
    );
    assert_eq!(
        outline("a.ts", "declare function incomplete(): { value: number }\n"),
        [entry(0, "function incomplete", 1, 1)]
    );
}
