//! HTML para Markdown, para o `fetch` (H12): títulos, parágrafos, ênfase, código, links, imagens,
//! listas, citações e tabelas viram a marcação do Markdown, e o que não é conteúdo (scripts,
//! estilos, o `head`, formulários) some.
//!
//! O conversor lê os tokens de [`super::html`] em ordem, com uma pilha dos elementos abertos: uma
//! tag fechada fora de ordem fecha os elementos abertos depois dela, e uma tag que não está aberta
//! é ignorada. Não há recursão, então nenhum aninhamento estoura a pilha.
//! A conversão recusa mais de 128 elementos aninhados ou 2 MiB de Markdown, para limitar a
//! expansão de prefixos e links antes da paginação.

use reqwest::Url;

use super::html::{Token, Tokens};

const MAX_DEPTH: usize = 128;
const MAX_MARKDOWN: usize = 2 * 1024 * 1024;

/// Converte o HTML de uma página em Markdown. Os links e as imagens relativos ficam absolutos a
/// partir de `base`, o endereço da página.
pub fn convert(html: &str, base: Option<&Url>) -> Result<String, String> {
    let mut converter = Converter::new(base);
    for token in Tokens::new(html) {
        match token {
            Token::Open { name, attributes } => converter.open(&name, &attributes),
            Token::Close { name } => converter.close(&name),
            Token::Text(text) => converter.text(&text),
        }
        converter.check_limits()?;
    }
    converter.finish()
}

/// Os elementos sem conteúdo nem tag de fechamento.
const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// Os elementos que não são conteúdo da página: nada dentro deles vira Markdown.
const SKIPPED: [&str; 15] = [
    "head", "script", "style", "noscript", "template", "svg", "math", "canvas", "iframe", "object",
    "select", "button", "textarea", "title", "dialog",
];

/// Os elementos que viram um bloco, separado do resto por uma linha vazia.
const BLOCKS: [&str; 21] = [
    "p",
    "div",
    "section",
    "article",
    "main",
    "header",
    "footer",
    "nav",
    "aside",
    "figure",
    "figcaption",
    "form",
    "fieldset",
    "details",
    "summary",
    "address",
    "dl",
    "dt",
    "dd",
    "caption",
    "center",
];

/// Os elementos de ênfase e a marcação de cada um.
const EMPHASIS: [(&str, &str); 7] = [
    ("strong", "**"),
    ("b", "**"),
    ("em", "*"),
    ("i", "*"),
    ("del", "~~"),
    ("s", "~~"),
    ("strike", "~~"),
];

/// O que fechar um elemento aberto faz.
#[derive(Debug, Clone, PartialEq, Eq)]
enum End {
    /// Nada: um elemento sem marcação, ou dentro de um elemento pulado.
    Nothing,
    /// Volta a converter o conteúdo: o elemento pulado fechou.
    Skip,
    /// Termina o bloco.
    Block,
    /// Fecha a ênfase com a marcação.
    Mark(&'static str),
    /// Fecha o texto do link com o endereço.
    Link(String),
    Pre,
    Quote,
    List,
    Item,
    Table,
    Row,
    Cell,
}

/// Um elemento aberto.
#[derive(Debug)]
struct Element {
    name: String,
    end: End,
}

#[derive(Debug)]
struct List {
    ordered: bool,
    next: u64,
}

#[derive(Debug, Default)]
struct Table {
    rows: usize,
    cells: usize,
}

struct Converter<'a> {
    base: Option<&'a Url>,
    out: Writer,
    open: Vec<Element>,
    /// Quantos elementos pulados estão abertos.
    skipped: usize,
    lists: Vec<List>,
    tables: Vec<Table>,
    /// A linguagem do bloco de código aberto, enquanto a cerca dele não foi escrita.
    fence: Option<String>,
    /// Quantos blocos de código estão abertos.
    pre: usize,
}

impl<'a> Converter<'a> {
    fn new(base: Option<&'a Url>) -> Self {
        Self {
            base,
            out: Writer::default(),
            open: Vec::new(),
            skipped: 0,
            lists: Vec::new(),
            tables: Vec::new(),
            fence: None,
            pre: 0,
        }
    }

    fn open(&mut self, name: &str, attributes: &[(String, String)]) {
        self.close_implied(name);
        if VOID.contains(&name) {
            if self.skipped == 0 {
                self.void(name, attributes);
            }
            return;
        }
        let end = if SKIPPED.contains(&name) {
            self.skipped += 1;
            End::Skip
        } else if self.skipped > 0 {
            End::Nothing
        } else {
            self.start(name, attributes)
        };
        self.open.push(Element {
            name: name.to_owned(),
            end,
        });
    }

    fn close(&mut self, name: &str) {
        let Some(position) = self.open.iter().rposition(|element| element.name == name) else {
            return;
        };
        while self.open.len() > position {
            if let Some(element) = self.open.pop() {
                self.end(element.end);
            }
        }
    }

    fn text(&mut self, text: &str) {
        if self
            .open
            .last()
            .is_some_and(|element| element.name == "head")
            && !text.trim().is_empty()
        {
            self.close("head");
        }
        if self.skipped > 0 {
            return;
        }
        if self.pre > 0 {
            self.write_fence();
            self.out.verbatim(text);
        } else {
            self.out.text(text);
        }
    }

    fn finish(mut self) -> Result<String, String> {
        while let Some(element) = self.open.pop() {
            self.end(element.end);
            self.check_limits()?;
        }
        Ok(self.out.finish())
    }

    fn check_limits(&self) -> Result<(), String> {
        if self.open.len() > MAX_DEPTH {
            return Err(
                "The HTML exceeds 128 nested elements; fetch a more specific page.".to_owned(),
            );
        }
        if let Some(error) = self.out.error {
            return Err(error.to_owned());
        }
        Ok(())
    }

    /// Fecha os elementos que a tag nova fecha sem a tag de fechamento deles, como um `li`
    /// aberto quando outro começa.
    fn close_implied(&mut self, name: &str) {
        while let Some(open) = self.open.last()
            && closes(name, &open.name)
        {
            if let Some(element) = self.open.pop() {
                self.end(element.end);
            }
        }
    }

    fn void(&mut self, name: &str, attributes: &[(String, String)]) {
        match name {
            "br" if self.pre > 0 => self.out.verbatim("\n"),
            "br" => self.out.line_break(),
            "hr" => {
                self.out.block();
                self.out.atom("---");
                self.out.block();
            }
            "img" => self.image(attributes),
            _ => {}
        }
    }

    fn image(&mut self, attributes: &[(String, String)]) {
        let alt = attribute(attributes, "alt").unwrap_or_default();
        match attribute(attributes, "src") {
            Some(src) if !src.starts_with("data:") => {
                let src = self.absolute(src);
                self.out.atom(&format!("![{alt}]({src})"));
            }
            _ if !alt.is_empty() => self.out.text(alt),
            _ => {}
        }
    }

    /// Escreve o começo do elemento e diz o que o fim dele faz.
    fn start(&mut self, name: &str, attributes: &[(String, String)]) -> End {
        if let Some(level) = heading(name) {
            self.out.block();
            self.out.mark(&format!("{} ", "#".repeat(level)));
            return End::Block;
        }
        if BLOCKS.contains(&name) {
            self.out.block();
            return End::Block;
        }
        if let Some((_, mark)) = EMPHASIS.iter().find(|(element, _)| *element == name) {
            self.out.mark(mark);
            return End::Mark(mark);
        }
        self.start_structure(name, attributes)
    }

    fn start_structure(&mut self, name: &str, attributes: &[(String, String)]) -> End {
        match name {
            "a" => self.start_link(attributes),
            "code" if self.pre > 0 => {
                if self.fence.is_some()
                    && let Some(language) = language(attributes)
                {
                    self.fence = Some(language);
                }
                End::Nothing
            }
            "code" => {
                self.out.mark("`");
                End::Mark("`")
            }
            "pre" => self.start_pre(attributes),
            "blockquote" => {
                self.out.block();
                self.out.indent("> ");
                End::Quote
            }
            "ul" | "ol" => self.start_list(name == "ol", attributes),
            "li" => self.start_item(),
            _ => self.start_table_part(name),
        }
    }

    fn start_link(&mut self, attributes: &[(String, String)]) -> End {
        match attribute(attributes, "href") {
            Some(href) if linkable(href) => {
                self.out.mark("[");
                End::Link(self.absolute(href))
            }
            _ => End::Nothing,
        }
    }

    fn start_pre(&mut self, attributes: &[(String, String)]) -> End {
        self.out.block();
        self.fence = Some(language(attributes).unwrap_or_default());
        self.pre += 1;
        End::Pre
    }

    fn start_list(&mut self, ordered: bool, attributes: &[(String, String)]) -> End {
        self.list_break();
        let next = attribute(attributes, "start")
            .and_then(|start| start.parse().ok())
            .unwrap_or(1);
        self.lists.push(List { ordered, next });
        End::List
    }

    fn start_item(&mut self) -> End {
        self.out.line();
        let marker = match self.lists.last_mut() {
            Some(list) if list.ordered => {
                let next = list.next;
                list.next = list.next.saturating_add(1);
                format!("{next}. ")
            }
            _ => "- ".to_owned(),
        };
        self.out.mark(&marker);
        self.out.indent(&" ".repeat(marker.len()));
        End::Item
    }

    fn start_table_part(&mut self, name: &str) -> End {
        match name {
            "table" => {
                self.out.block();
                self.tables.push(Table::default());
                End::Table
            }
            "tr" if !self.tables.is_empty() => {
                self.out.line();
                self.out.atom("|");
                if let Some(table) = self.tables.last_mut() {
                    table.cells = 0;
                }
                End::Row
            }
            "td" | "th" if !self.tables.is_empty() => {
                self.out.space = true;
                self.out.cells += 1;
                End::Cell
            }
            _ => End::Nothing,
        }
    }

    fn end(&mut self, end: End) {
        match end {
            End::Nothing => {}
            End::Skip => self.skipped -= 1,
            End::Block => self.out.block(),
            End::Mark(mark) => self.out.close_mark(mark),
            End::Link(href) => self.out.close_mark(&format!("]({href})")),
            End::Pre => self.end_pre(),
            End::Quote => {
                self.out.dedent();
                self.out.block();
            }
            End::Item => {
                self.out.dedent();
                self.out.line();
            }
            End::List => {
                self.lists.pop();
                self.list_break();
            }
            End::Table | End::Row | End::Cell => self.end_table_part(&end),
        }
    }

    fn end_pre(&mut self) {
        self.write_fence();
        self.out.verbatim_line_end();
        self.out.verbatim("```");
        self.pre -= 1;
        self.out.block();
    }

    fn end_table_part(&mut self, end: &End) {
        match end {
            End::Cell => {
                self.out.cells -= 1;
                self.out.close_mark(" |");
                if let Some(table) = self.tables.last_mut() {
                    table.cells += 1;
                }
            }
            End::Row => {
                if let Some(table) = self.tables.last_mut()
                    && table.rows == 0
                    && table.cells > 0
                {
                    let separator = format!("|{}", " --- |".repeat(table.cells));
                    self.out.line();
                    self.out.atom(&separator);
                }
                if let Some(table) = self.tables.last_mut() {
                    table.rows += 1;
                }
                self.out.line();
            }
            _ => {
                self.tables.pop();
                self.out.block();
            }
        }
    }

    /// Uma lista dentro de um item de outra lista fica colada nele; as outras são blocos.
    fn list_break(&mut self) {
        if self.lists.is_empty() {
            self.out.block();
        } else {
            self.out.line();
        }
    }

    /// Escreve a cerca de abertura do bloco de código, se ela ainda não foi escrita.
    fn write_fence(&mut self) {
        if let Some(language) = self.fence.take() {
            self.out.atom(&format!("```{language}"));
            self.out.verbatim("\n");
            self.out.skip_newline = true;
        }
    }

    fn absolute(&self, link: &str) -> String {
        self.base
            .and_then(|base| base.join(link).ok())
            .map_or_else(|| link.to_owned(), String::from)
    }
}

/// Se abrir `opening` fecha o elemento aberto `open` sem a tag de fechamento dele.
fn closes(opening: &str, open: &str) -> bool {
    match open {
        "head" => !matches!(
            opening,
            "base" | "link" | "meta" | "title" | "noscript" | "style" | "script" | "template"
        ),
        "p" => BLOCKS.contains(&opening) || heading(opening).is_some() || is_structure(opening),
        "li" => opening == "li",
        "dt" | "dd" => matches!(opening, "dt" | "dd"),
        "td" | "th" => matches!(opening, "td" | "th" | "tr"),
        "tr" => opening == "tr",
        _ => false,
    }
}

fn is_structure(name: &str) -> bool {
    matches!(
        name,
        "pre" | "blockquote" | "ul" | "ol" | "li" | "table" | "hr"
    )
}

/// Se o link leva a outro lugar: nem vazio, nem uma âncora da própria página, nem JavaScript.
fn linkable(href: &str) -> bool {
    !href.is_empty()
        && !href.starts_with('#')
        && !href
            .get(..11)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("javascript:"))
}

fn heading(name: &str) -> Option<usize> {
    let level = name.strip_prefix('h')?.parse().ok()?;
    (1..=6).contains(&level).then_some(level)
}

fn attribute<'a>(attributes: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attributes
        .iter()
        .find(|(attribute, _)| attribute == name)
        .map(|(_, value)| value.as_str())
}

/// A linguagem de um bloco de código, pela classe `language-…` ou `lang-…`.
fn language(attributes: &[(String, String)]) -> Option<String> {
    attribute(attributes, "class")?
        .split_whitespace()
        .find_map(|class| {
            class
                .strip_prefix("language-")
                .or_else(|| class.strip_prefix("lang-"))
        })
        .map(str::to_owned)
}

/// O Markdown sendo escrito: quebras de linha adiadas até o próximo conteúdo, espaços em branco
/// colapsados e os prefixos das citações e dos itens de lista no começo de cada linha.
#[derive(Debug, Default)]
struct Writer {
    out: String,
    error: Option<&'static str>,
    /// Os prefixos de cada linha, de fora para dentro.
    prefixes: Vec<String>,
    /// Quantas quebras de linha esperam o próximo conteúdo: 1 para outra linha, 2 para outro
    /// bloco.
    breaks: usize,
    /// Um espaço espera o próximo conteúdo.
    space: bool,
    /// Se a linha ainda não tem conteúdo depois do prefixo, e um espaço no começo dela some.
    fresh: bool,
    /// Quantas células de tabela estão abertas: nelas, as quebras viram espaços.
    cells: usize,
    /// O próximo texto verbatim pula uma quebra de linha no começo, como o HTML faz logo depois
    /// de `<pre>`.
    skip_newline: bool,
}

impl Writer {
    fn push(&mut self, text: &str) {
        if self.out.len().saturating_add(text.len()) > MAX_MARKDOWN {
            self.error = Some(
                "The HTML expands to more than 2 MiB of Markdown; fetch a more specific page.",
            );
        } else if self.error.is_none() {
            self.out.push_str(text);
        }
    }

    /// O próximo conteúdo começa outro bloco.
    fn block(&mut self) {
        self.want_breaks(2);
    }

    /// O próximo conteúdo começa outra linha.
    fn line(&mut self) {
        self.want_breaks(1);
    }

    fn line_break(&mut self) {
        self.line();
    }

    fn want_breaks(&mut self, breaks: usize) {
        if self.cells > 0 {
            self.space = true;
        } else if !self.out.is_empty() && !self.fresh {
            self.breaks = self.breaks.max(breaks);
        }
    }

    fn indent(&mut self, prefix: &str) {
        self.prefixes.push(prefix.to_owned());
    }

    fn dedent(&mut self) {
        self.prefixes.pop();
    }

    /// Texto da página: os espaços em branco viram um espaço só.
    fn text(&mut self, text: &str) {
        for character in text.chars() {
            if character.is_whitespace() {
                self.space = true;
            } else {
                self.flush();
                self.push(character.encode_utf8(&mut [0; 4]));
            }
            if self.error.is_some() {
                return;
            }
        }
    }

    /// A marcação que abre um trecho: vai depois das quebras e do espaço que esperam, e o espaço
    /// logo depois dela some.
    fn mark(&mut self, mark: &str) {
        self.atom(mark);
        self.fresh = true;
    }

    /// Uma marcação inteira, como uma imagem: vai depois das quebras e do espaço que esperam.
    fn atom(&mut self, atom: &str) {
        self.flush();
        self.push(atom);
    }

    /// A marcação que fecha um trecho: fica colada no conteúdo, antes do espaço que espera.
    fn close_mark(&mut self, mark: &str) {
        self.push(mark);
    }

    /// Texto de bloco de código, como veio, com os prefixos em cada linha nova.
    fn verbatim(&mut self, text: &str) {
        let text = if std::mem::take(&mut self.skip_newline) {
            text.strip_prefix('\n').unwrap_or(text)
        } else {
            text
        };
        let prefix = self.prefixes.concat();
        for line in text.split_inclusive('\n') {
            self.push(line);
            if line.ends_with('\n') {
                self.push(&prefix);
            }
            if self.error.is_some() {
                return;
            }
        }
    }

    /// Termina a linha do bloco de código, se o texto dele não terminou numa.
    fn verbatim_line_end(&mut self) {
        let line_start = format!("\n{}", self.prefixes.concat());
        if !self.out.ends_with(&line_start) {
            self.verbatim("\n");
        }
    }

    /// Escreve as quebras de linha e o espaço que esperam o conteúdo.
    fn flush(&mut self) {
        if self.breaks > 0 || self.out.is_empty() {
            let prefix = self.prefixes.concat();
            if self.breaks > 1 {
                self.push("\n");
                self.push(prefix.trim_end());
            }
            if self.breaks > 0 {
                self.push("\n");
            }
            self.push(&prefix);
            self.breaks = 0;
            self.space = false;
        } else if self.space && !self.fresh {
            self.push(" ");
        }
        self.space = false;
        self.fresh = false;
    }

    fn finish(self) -> String {
        let trimmed = self.out.trim();
        if trimmed.is_empty() {
            String::new()
        } else {
            format!("{trimmed}\n")
        }
    }
}

#[cfg(test)]
#[path = "markdown_tests.rs"]
mod tests;
