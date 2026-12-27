//! Finds `rsx!` nodes and properties in Rust source that may be half typed.
//!
//! A real parser rejects the unfinished code that completion is for, so this
//! follows the entry rules in `tui-lipan-macro/src/rsx_ast.rs` one token at a
//! time. Everything the macro reads as a Rust expression stays opaque.

use std::ops::Range;

/// A widget/node name together with its optional path qualifier (e.g. `Some("model")`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeRef<'a> {
    pub qualifier: Option<&'a str>,
    pub name: &'a str,
}

/// A place where a new `rsx!` entry can start.
#[derive(Debug, PartialEq)]
pub struct Entry<'a> {
    /// The partly typed name, empty when there is none.
    pub word: Range<usize>,
    /// The widget around the entry, or `None` for the macro's root node.
    pub parent: Option<NodeRef<'a>>,
    /// Loops and conditions hold children only.
    pub properties: bool,
    /// Properties the parent sets, before or after this place.
    pub used: Vec<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Symbol<'a> {
    Node(NodeRef<'a>),
    Property { node: NodeRef<'a>, name: &'a str },
}

/// A parsed `rsx!` node collected for conservative diagnostics.
#[derive(Debug)]
pub struct ParsedNode<'a> {
    pub name: &'a str,
    pub name_range: Range<usize>,
    /// Path prefix before `name`, e.g. `Some("tui_lipan::prelude")` or `Some("model")`.
    pub qualifier: Option<&'a str>,
    pub is_root: bool,
    pub closed: bool,
    /// True if the node ends with an unfinished property name or empty value before `}`.
    pub incomplete: bool,
    pub properties: Vec<ParsedProperty<'a>>,
    /// Sibling child lists: index 0 is direct children, followed by each `for`/`if`/`else` body.
    pub child_groups: Vec<Vec<ParsedChild<'a>>>,
}

#[derive(Debug)]
pub struct ParsedProperty<'a> {
    pub name: &'a str,
    pub range: Range<usize>,
}

#[derive(Debug)]
pub enum ParsedChild<'a> {
    Node {
        name: &'a str,
        qualifier: Option<&'a str>,
        range: Range<usize>,
    },
    ControlFlow {
        range: Range<usize>,
    },
}

/// Returns true if a node's path qualifier refers to a bare or `tui_lipan` widget path
/// rather than an unrelated module (such as `model::Text`).
pub fn is_builtin_path(qualifier: Option<&str>) -> bool {
    let Some(raw) = qualifier else {
        return true;
    };
    let trimmed = raw.trim().trim_start_matches("::").trim();
    let first = trimmed.split("::").next().unwrap_or("").trim();
    matches!(first, "tui_lipan" | "prelude" | "widgets")
}

/// Find the entry being written at `offset`. `is_node` recognizes `(qualifier, name)` widgets.
pub fn entry_at<'a>(
    text: &'a str,
    offset: usize,
    is_node: &dyn Fn(Option<&str>, &str) -> bool,
) -> Option<Entry<'a>> {
    let mut scanner = Scanner::new(text, is_node);
    let mut next = lex(text, 0);
    // Punctuation before the cursor counts. A touched word is being completed.
    while let Some(token) = next
        && (token.end < offset || matches!(token.kind, Kind::Punct(_)) && token.start < offset)
    {
        scanner.advance(token);
        next = lex(text, token.end);
    }
    let touched = next.filter(|token| token.start < offset);
    if touched.is_some_and(|token| token.kind != Kind::Word) {
        return None;
    }
    let depth = scanner.blocks.len() - 1;
    let block = &scanner.blocks[depth];
    let after_separator = matches!(block.state, State::Start { value: false });
    // Offer names after a missing comma too, but only once one is being typed.
    let after_entry = touched.is_some()
        && block.scope != Scope::Root
        && scanner.previous != Some(Kind::Punct(PATH))
        && matches!(block.state, State::Done | State::Path { value: false, .. });
    if block.scope == Scope::Rust || block.in_list() || !(after_separator || after_entry) {
        return None;
    }
    let (parent, properties) = match block.scope {
        Scope::Node(node) => (Some(node), true),
        Scope::Children(node) => (Some(node), false),
        Scope::Root | Scope::Rust => (None, false),
    };
    let word = touched.map_or(offset..offset, |token| token.start..token.end);

    // Read on to the end of the block for the properties below the cursor.
    let mut used = block.used.clone();
    let mut skip = touched.is_some();
    while let Some(token) = next {
        if skip && token.kind == Kind::Punct(b':') {
            // The touched word is itself a property, so it is not used elsewhere.
            scanner.blocks[depth].state = State::Start { value: true };
            scanner.previous = Some(token.kind);
        } else {
            scanner.advance(token);
        }
        skip = skip && token.start < offset;
        match scanner.blocks.get(depth) {
            Some(block) => used.clone_from(&block.used),
            None => break,
        }
        next = lex(text, token.end);
    }
    Some(Entry {
        word,
        parent,
        properties,
        used,
    })
}

/// Find the widget or property name at `offset`.
pub fn symbol_at<'a>(
    text: &'a str,
    offset: usize,
    is_node: &dyn Fn(Option<&str>, &str) -> bool,
) -> Option<(Range<usize>, Symbol<'a>)> {
    let mut scanner = Scanner::new(text, is_node);
    let mut next = lex(text, 0);
    while let Some(token) = next {
        if let Some((name, symbol)) = scanner.advance(token)
            && (name.start..=name.end).contains(&offset)
        {
            return Some((name.start..name.end, symbol));
        }
        next = lex(text, token.end);
    }
    None
}

/// Collect all `rsx!` nodes in `text` for conservative diagnostics.
pub fn parse_nodes<'a>(
    text: &'a str,
    is_node: &dyn Fn(Option<&str>, &str) -> bool,
) -> Vec<ParsedNode<'a>> {
    let mut scanner = Scanner::new(text, is_node);
    scanner.collect_nodes = true;
    let mut next = lex(text, 0);
    while let Some(token) = next {
        scanner.advance(token);
        next = lex(text, token.end);
    }
    scanner.finish_nodes()
}

/// The next token that is not a comment, as its first byte.
pub fn following(text: &str, offset: usize) -> Option<u8> {
    let mut token = lex(text, offset)?;
    while token.kind == Kind::Comment {
        token = lex(text, token.end)?;
    }
    Some(text.as_bytes()[token.start])
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Word,
    /// One ASCII character, or `PATH` and `OR` for `::` and `||`.
    Punct(u8),
    /// Strings, characters, numbers, lifetimes and symbols outside ASCII.
    Literal,
    Comment,
}

const PATH: u8 = 0x80;
const OR: u8 = 0x81;

#[derive(Clone, Copy)]
struct Token {
    kind: Kind,
    start: usize,
    end: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope<'a> {
    Rust,
    Root,
    Node(NodeRef<'a>),
    /// The body of a `for` or `if` inside this node.
    Children(NodeRef<'a>),
}

#[derive(Clone, Copy)]
enum State {
    /// Before an entry, or before a property's value.
    Start { value: bool },
    /// After a path that may name a property or a node.
    Path {
        path_start: usize,
        name: Token,
        value: bool,
    },
    /// Inside a Rust expression.
    Expr,
    /// Between `if` or `for` and its body. Braces in a pattern or after a
    /// keyword such as `match` belong to the header.
    Header {
        keyword: Token,
        pattern: bool,
        block: bool,
    },
    /// After the closing brace of a child.
    Done,
}

struct Block<'a> {
    open: u8,
    scope: Scope<'a>,
    state: State,
    used: Vec<&'a str>,
    closure: bool,
    generics: usize,
    /// Index into `Scanner::nodes` when this block is a `Scope::Node` or `Scope::Children`.
    node_index: Option<usize>,
    /// Index into `ParsedNode::child_groups` for this block.
    child_group: usize,
}

impl Block<'_> {
    /// Commas between closure parameters or generic arguments separate no entries.
    fn in_list(&self) -> bool {
        self.closure || self.generics > 0
    }
}

struct Scanner<'a, 'n> {
    text: &'a str,
    is_node: &'n dyn Fn(Option<&str>, &str) -> bool,
    /// Open delimiters, below one block for the file.
    blocks: Vec<Block<'a>>,
    previous: Option<Kind>,
    /// The previous token, if it was a word.
    word: &'a str,
    /// Whether the previous two tokens were `rsx` and `!`.
    is_macro: bool,
    collect_nodes: bool,
    nodes: Vec<ParsedNode<'a>>,
}

impl<'a, 'n> Scanner<'a, 'n> {
    fn new(text: &'a str, is_node: &'n dyn Fn(Option<&str>, &str) -> bool) -> Self {
        let mut scanner = Self {
            text,
            is_node,
            blocks: Vec::new(),
            previous: None,
            word: "",
            is_macro: false,
            collect_nodes: false,
            nodes: Vec::new(),
        };
        scanner.push(0, Scope::Rust, None, 0);
        scanner
    }

    fn finish_nodes(self) -> Vec<ParsedNode<'a>> {
        self.nodes
    }

    fn push(&mut self, open: u8, scope: Scope<'a>, node_index: Option<usize>, child_group: usize) {
        self.blocks.push(Block {
            open,
            scope,
            state: State::Start { value: false },
            used: Vec::new(),
            closure: false,
            generics: 0,
            node_index,
            child_group,
        });
    }

    fn qualifier(&self, path_start: usize, name: Token) -> Option<&'a str> {
        if path_start >= name.start {
            return None;
        }
        let prefix = self.text[path_start..name.start].trim();
        let prefix = prefix.strip_suffix("::").unwrap_or(prefix).trim();
        (!prefix.is_empty()).then_some(prefix)
    }

    fn slice(&self, token: Token) -> &'a str {
        &self.text[token.start..token.end]
    }

    /// Read one token. Returns a name once the token after it settles its role.
    fn advance(&mut self, token: Token) -> Option<(Token, Symbol<'a>)> {
        if token.kind == Kind::Comment {
            return None;
        }
        let word = match token.kind {
            Kind::Word => self.slice(token),
            _ => "",
        };
        let symbol = match token.kind {
            Kind::Punct(open @ (b'{' | b'(' | b'[')) => self.open(open),
            Kind::Punct(close @ (b'}' | b')' | b']')) => {
                self.close(close);
                None
            }
            _ => self.within(token, word),
        };
        self.is_macro = token.kind == Kind::Punct(b'!') && self.word == "rsx";
        self.word = word;
        self.previous = Some(token.kind);
        symbol
    }

    fn open(&mut self, open: u8) -> Option<(Token, Symbol<'a>)> {
        let block = self.blocks.last().expect("the file block stays open");
        let parent_scope = block.scope;
        let parent_state = block.state;
        let parent_in_list = block.in_list();
        let parent_node_index = block.node_index;
        let parent_child_group = block.child_group;

        let mut symbol = None;
        let mut scope = Scope::Rust;
        let mut state = State::Expr;
        let mut new_node_index = None;
        let mut new_child_group = 0;

        match parent_state {
            State::Path {
                path_start,
                name,
                value,
            } if open == b'{' && !parent_in_list && name.kind == Kind::Word => {
                let text = &self.text[name.start..name.end];
                let qualifier = self.qualifier(path_start, name);
                // A value may also be a struct literal such as `Padding { .. }` or `model::Text { .. }`.
                let is_node_value = value && (self.is_node)(qualifier, text);
                if parent_scope != Scope::Rust && (!value || is_node_value) {
                    let node_ref = NodeRef {
                        qualifier,
                        name: text,
                    };
                    scope = Scope::Node(node_ref);
                    symbol = Some((name, Symbol::Node(node_ref)));
                    if !value {
                        state = State::Done;
                    }
                    if self.collect_nodes {
                        let child_range = name.start..name.end;
                        if !value
                            && let Some(parent_idx) = parent_node_index
                            && let Some(group) = self.nodes[parent_idx]
                                .child_groups
                                .get_mut(parent_child_group)
                        {
                            group.push(ParsedChild::Node {
                                name: text,
                                qualifier,
                                range: child_range.clone(),
                            });
                        }
                        let idx = self.nodes.len();
                        self.nodes.push(ParsedNode {
                            name: text,
                            name_range: child_range,
                            qualifier,
                            is_root: parent_scope == Scope::Root,
                            closed: false,
                            incomplete: false,
                            properties: Vec::new(),
                            child_groups: vec![Vec::new()],
                        });
                        new_node_index = Some(idx);
                    }
                }
            }
            State::Header {
                keyword,
                pattern,
                block: inner,
            } => {
                state = State::Header {
                    keyword,
                    pattern,
                    block: inner && open != b'{',
                };
                if open == b'{'
                    && !pattern
                    && !inner
                    && let Scope::Node(parent) | Scope::Children(parent) = parent_scope
                {
                    scope = Scope::Children(parent);
                    state = State::Done;
                    if self.collect_nodes
                        && let Some(parent_idx) = parent_node_index
                    {
                        if let Some(group) = self.nodes[parent_idx]
                            .child_groups
                            .get_mut(parent_child_group)
                        {
                            group.push(ParsedChild::ControlFlow {
                                range: keyword.start..keyword.end,
                            });
                        }
                        let group_idx = self.nodes[parent_idx].child_groups.len();
                        self.nodes[parent_idx].child_groups.push(Vec::new());
                        new_node_index = Some(parent_idx);
                        new_child_group = group_idx;
                    }
                }
            }
            _ => {}
        }

        self.blocks
            .last_mut()
            .expect("the file block stays open")
            .state = state;
        if self.is_macro {
            scope = Scope::Root;
        }
        self.push(open, scope, new_node_index, new_child_group);
        symbol
    }

    fn close(&mut self, close: u8) {
        let open = match close {
            b'}' => b'{',
            b')' => b'(',
            _ => b'[',
        };
        // Skip delimiters left open in unfinished code.
        if let Some(depth) = self.blocks.iter().rposition(|block| block.open == open) {
            if self.collect_nodes && open == b'{' {
                let closing = &self.blocks[depth];
                if matches!(closing.scope, Scope::Node(_))
                    && let Some(idx) = closing.node_index
                {
                    let node = &mut self.nodes[idx];
                    node.closed = true;
                    node.incomplete = matches!(
                        closing.state,
                        State::Path { value: false, .. } | State::Start { value: true }
                    );
                }
            }
            self.blocks.truncate(depth);
        }
    }

    fn within(&mut self, token: Token, word: &'a str) -> Option<(Token, Symbol<'a>)> {
        let text = self.text;
        let collect_nodes = self.collect_nodes;
        let after_value = match self.previous {
            Some(Kind::Word) => self.word != "move",
            Some(Kind::Punct(p)) => matches!(p, b')' | b']' | b'}' | b'?'),
            Some(Kind::Literal) => true,
            Some(Kind::Comment) | None => false,
        };
        let previous = self.previous;
        let block = self.blocks.last_mut().expect("the file block stays open");
        if block.scope == Scope::Rust {
            return None;
        }
        match token.kind {
            Kind::Punct(b'|') if block.closure || !after_value => {
                block.closure = !block.closure;
                block.state = State::Expr;
                return None;
            }
            Kind::Punct(b'<') if block.generics > 0 || previous == Some(Kind::Punct(PATH)) => {
                block.generics += 1;
                return None;
            }
            Kind::Punct(b'>') if block.generics > 0 => {
                let arrow = matches!(previous, Some(Kind::Punct(b'-' | b'=')));
                block.generics -= usize::from(!arrow);
                return None;
            }
            _ if block.in_list() => return None,
            _ => {}
        }
        let root = block.scope == Scope::Root;
        block.state = match (block.state, token.kind) {
            (
                State::Header {
                    keyword,
                    pattern,
                    block,
                },
                _,
            ) => State::Header {
                keyword,
                pattern: match word {
                    "let" => true,
                    "in" => false,
                    _ => pattern && token.kind != Kind::Punct(b'='),
                },
                block: block || matches!(word, "match" | "unsafe" | "loop"),
            },
            (_, Kind::Punct(b',' | b';')) if !root => State::Start { value: false },
            // A leading `::`, then the rest of a path.
            (State::Start { value }, Kind::Punct(PATH)) => State::Path {
                path_start: token.start,
                name: token,
                value,
            },
            (state @ State::Path { .. }, Kind::Punct(PATH)) => state,
            (
                State::Path {
                    path_start, value, ..
                },
                Kind::Word,
            ) if previous == Some(Kind::Punct(PATH)) => State::Path {
                path_start,
                name: token,
                value,
            },
            (
                State::Path {
                    name, value: false, ..
                },
                Kind::Punct(b':'),
            ) => {
                let Scope::Node(node) = block.scope else {
                    block.state = State::Expr;
                    return None;
                };
                let property = &text[name.start..name.end];
                block.used.push(property);
                block.state = State::Start { value: true };
                if collect_nodes && let Some(idx) = block.node_index {
                    self.nodes[idx].properties.push(ParsedProperty {
                        name: property,
                        range: name.start..name.end,
                    });
                }
                let symbol = Symbol::Property {
                    node,
                    name: property,
                };
                return Some((name, symbol));
            }
            (State::Start { value: true }, Kind::Word) => path_or_expr(token, word, true),
            // A word after a finished entry means that only the comma is missing.
            (
                State::Start { value: false } | State::Path { value: false, .. } | State::Done,
                Kind::Word,
            ) => match word {
                "if" | "for" if !root => State::Header {
                    keyword: token,
                    pattern: word == "for",
                    block: false,
                },
                "else" if matches!(block.state, State::Done) => State::Header {
                    keyword: token,
                    pattern: false,
                    block: false,
                },
                _ => path_or_expr(token, word, false),
            },
            _ => State::Expr,
        };
        None
    }
}

fn path_or_expr(name: Token, word: &str, value: bool) -> State {
    const KEYWORDS: &[&str] = &[
        "async", "break", "const", "continue", "false", "for", "if", "let", "loop", "match",
        "move", "return", "static", "true", "unsafe", "while",
    ];
    if KEYWORDS.contains(&word) {
        State::Expr
    } else {
        State::Path {
            path_start: name.start,
            name,
            value,
        }
    }
}

/// Rust tokens and byte positions, skipping comments and keeping literals
/// whole. Also used for method lookup and the playground's copied imports.
pub(crate) fn code_tokens(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let token = lex(text, at)?;
        at = token.end;
        Some(token)
    })
    .filter(|t| t.kind != Kind::Comment)
    .map(|t| (t.start, &text[t.start..t.end]))
}

/// Read the token at or after `start`, including unfinished ones.
fn lex(text: &str, start: usize) -> Option<Token> {
    let rest = text[start..].trim_start();
    let start = text.len() - rest.len();
    let first = rest.chars().next()?;
    let (kind, length) = match first {
        '/' if rest.starts_with("//") => (Kind::Comment, rest.find('\n').unwrap_or(rest.len())),
        '/' if rest.starts_with("/*") => (Kind::Comment, block_comment(rest)),
        '"' => (Kind::Literal, quoted(rest, 0)),
        '\'' => (Kind::Literal, quote(rest)),
        '0'..='9' => (Kind::Literal, number(rest)),
        ':' if rest.starts_with("::") => (Kind::Punct(PATH), 2),
        '|' if rest.starts_with("||") => (Kind::Punct(OR), 2),
        _ if is_word(first) => match prefixed_string(rest) {
            Some(length) => (Kind::Literal, length),
            None => (Kind::Word, word_length(rest)),
        },
        _ if first.is_ascii() => (Kind::Punct(first as u8), 1),
        _ => (Kind::Literal, first.len_utf8()),
    };
    Some(Token {
        kind,
        start,
        end: start + length,
    })
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn word_length(rest: &str) -> usize {
    rest.find(|c| !is_word(c)).unwrap_or(rest.len())
}

fn number(rest: &str) -> usize {
    let whole = word_length(rest);
    match rest[whole..].strip_prefix('.') {
        Some(fraction) if fraction.starts_with(|c: char| c.is_ascii_digit()) => {
            whole + 1 + word_length(fraction)
        }
        _ => whole,
    }
}

/// Measure a literal whose opening quote is at `open`.
fn quoted(rest: &str, open: usize) -> usize {
    let bytes = rest.as_bytes();
    let mut at = open + 1;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            byte if byte == bytes[open] => return at + 1,
            _ => at += 1,
        }
    }
    rest.len()
}

/// Tell `'a'` from the lifetime `'a`.
fn quote(rest: &str) -> usize {
    let mut chars = rest[1..].chars();
    match (chars.next(), chars.next()) {
        (Some('\\'), _) => quoted(rest, 0),
        (Some(c), Some('\'')) => c.len_utf8() + 2,
        _ => 1 + word_length(&rest[1..]),
    }
}

/// Measure `b"…"`, `c"…"` and raw strings such as `r#"…"#`.
fn prefixed_string(rest: &str) -> Option<usize> {
    let prefix = word_length(rest);
    let hashes = rest[prefix..].bytes().take_while(|b| *b == b'#').count();
    let open = prefix + hashes;
    if !rest[open..].starts_with('"') {
        return None;
    }
    match &rest[..prefix] {
        "b" | "c" if hashes == 0 => Some(quoted(rest, open)),
        "r" | "br" | "cr" => {
            let close = format!("\"{}", "#".repeat(hashes));
            let body = &rest[open + 1..];
            Some(
                body.find(&close)
                    .map_or(rest.len(), |at| open + 1 + at + close.len()),
            )
        }
        _ => None,
    }
}

/// Block comments nest.
fn block_comment(rest: &str) -> usize {
    let bytes = rest.as_bytes();
    let mut depth = 0;
    let mut at = 0;
    while at < bytes.len() {
        match bytes.get(at..at + 2) {
            Some(b"/*") => depth += 1,
            Some(b"*/") => depth -= 1,
            _ => {
                at += 1;
                continue;
            }
        }
        at += 2;
        if depth == 0 {
            return at;
        }
    }
    rest.len()
}
