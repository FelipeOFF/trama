//! O fim dos blocos entre chaves de um arquivo de código, numa passada só: cada `{` com a linha
//! do `}` que o fecha e cada `;`, sem contar os que estão em comentários e strings.
//!
//! Os parênteses e colchetes contam por nível de chave, para que uma declaração encontre o seu
//! bloco mesmo com chaves nos parâmetros, como `function f({ a }) {`.

/// Um `{` ou um `;` fora de comentários e strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stop {
    /// A linha, contada de 0.
    pub line: usize,
    /// Quantos parênteses e colchetes estão abertos no nível de chave dele.
    pub depth: usize,
    /// A linha do `}` que fecha um `{`; `None` num `;`.
    pub closes_at: Option<usize>,
}

/// Os `{` e `;` de um arquivo, em ordem, e a profundidade de parênteses no começo de cada linha.
#[derive(Debug, Default)]
pub struct Braces {
    pub stops: Vec<Stop>,
    /// A profundidade de parênteses no começo de cada linha, contada de 0.
    pub line_depth: Vec<usize>,
}

impl Braces {
    /// O primeiro `{` ou `;` da linha `line` até a linha `until`, inclusive, com a mesma
    /// profundidade de parênteses do começo da linha `line`.
    pub fn first_stop(&self, line: usize, until: usize) -> Option<Stop> {
        let depth = self.line_depth.get(line).copied().unwrap_or_default();
        let from = self.stops.partition_point(|stop| stop.line < line);
        self.stops[from..]
            .iter()
            .take_while(|stop| stop.line <= until)
            .find(|stop| stop.depth == depth)
            .copied()
    }
}

/// A sintaxe de comentários e strings que a passada pula.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Syntax {
    /// `'` abre um caractere ou um lifetime, e `r#"…"#` é uma string crua.
    Rust,
    /// `'` e a crase abrem strings, como em C, Java, Go e JavaScript.
    CLike,
}

/// Passa pelo texto e devolve os blocos dele.
pub fn scan(text: &str, syntax: Syntax) -> Braces {
    let mut scanner = Scanner {
        chars: text.chars().collect(),
        at: 0,
        line: 0,
        syntax,
        depth: 0,
        open: Vec::new(),
        braces: Braces {
            stops: Vec::new(),
            line_depth: vec![0],
        },
    };
    scanner.run();
    let last = scanner.line;
    for (index, _) in scanner.open.drain(..) {
        scanner.braces.stops[index].closes_at = Some(last);
    }
    scanner.braces
}

struct Scanner {
    chars: Vec<char>,
    at: usize,
    line: usize,
    syntax: Syntax,
    /// Os parênteses e colchetes abertos no nível de chave atual.
    depth: usize,
    /// As chaves abertas: o índice delas em `stops` e a profundidade de parênteses de fora.
    open: Vec<(usize, usize)>,
    braces: Braces,
}

impl Scanner {
    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.at + ahead).copied()
    }

    fn run(&mut self) {
        while let Some(character) = self.peek(0) {
            self.at += 1;
            match character {
                '\n' => self.new_line(),
                '/' if self.peek(0) == Some('/') => self.skip_line(),
                '/' if self.peek(0) == Some('*') => self.skip_block_comment(),
                '"' => self.skip_string('"'),
                '`' if self.syntax == Syntax::CLike => self.skip_string('`'),
                '\'' => self.quote(),
                'r' if self.syntax == Syntax::Rust => self.raw_string(),
                _ => self.code(character),
            }
        }
    }

    fn code(&mut self, character: char) {
        match character {
            '(' | '[' => self.depth += 1,
            ')' | ']' => self.depth = self.depth.saturating_sub(1),
            '{' => self.open_brace(),
            '}' => self.close_brace(),
            ';' => {
                self.stop(None);
            }
            _ => {}
        }
    }

    fn new_line(&mut self) {
        self.line += 1;
        self.braces.line_depth.push(self.depth);
    }

    fn stop(&mut self, closes_at: Option<usize>) -> usize {
        self.braces.stops.push(Stop {
            line: self.line,
            depth: self.depth,
            closes_at,
        });
        self.braces.stops.len() - 1
    }

    fn open_brace(&mut self) {
        let index = self.stop(Some(self.line));
        self.open.push((index, self.depth));
        self.depth = 0;
    }

    fn close_brace(&mut self) {
        if let Some((index, depth)) = self.open.pop() {
            self.braces.stops[index].closes_at = Some(self.line);
            self.depth = depth;
        }
    }

    fn skip_line(&mut self) {
        while self.peek(0).is_some_and(|c| c != '\n') {
            self.at += 1;
        }
    }

    fn skip_block_comment(&mut self) {
        self.at += 1;
        while let Some(character) = self.peek(0) {
            self.at += 1;
            if character == '\n' {
                self.new_line();
            } else if character == '*' && self.peek(0) == Some('/') {
                self.at += 1;
                return;
            }
        }
    }

    /// Pula uma string até a aspa que a fecha, com as barras de escape.
    fn skip_string(&mut self, quote: char) {
        while let Some(character) = self.peek(0) {
            self.at += 1;
            match character {
                '\\' => self.at += 1,
                '\n' => self.new_line(),
                _ if character == quote => return,
                _ => {}
            }
        }
    }

    /// Em Rust, `'` abre um caractere só quando ele fecha logo; senão, é um lifetime.
    fn quote(&mut self) {
        if self.syntax == Syntax::CLike || self.peek(0) == Some('\\') {
            self.skip_string('\'');
        } else if self.peek(1) == Some('\'') {
            self.at += 2;
        }
    }

    /// Uma string crua de Rust com `#`, como `r#"…"#`, que pode ter aspas dentro.
    fn raw_string(&mut self) {
        let before = self.at.checked_sub(2).and_then(|at| self.chars.get(at));
        if before.is_some_and(|c| c.is_alphanumeric() || *c == '_') {
            return;
        }
        let hashes = self.chars[self.at..]
            .iter()
            .take_while(|&&c| c == '#')
            .count();
        if hashes == 0 || self.peek(hashes) != Some('"') {
            return;
        }
        self.at += hashes + 1;
        let closing: Vec<char> = std::iter::once('"')
            .chain(std::iter::repeat_n('#', hashes))
            .collect();
        while let Some(character) = self.peek(0) {
            if self.chars[self.at..].starts_with(&closing) {
                self.at += closing.len();
                return;
            }
            self.at += 1;
            if character == '\n' {
                self.new_line();
            }
        }
    }
}
