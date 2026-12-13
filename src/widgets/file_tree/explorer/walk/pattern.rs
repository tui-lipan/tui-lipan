//! Git-style wildcards match bytes, with a second layer for whole path components.

use std::collections::HashMap;

/// Preserve last-match priority across exact names, simple extensions and
/// general wildcards without checking every "*.ext" rule on every file.
#[derive(Default)]
pub(super) struct Patterns {
    names: HashMap<Box<[u8]>, (usize, bool)>,
    extensions: HashMap<Box<[u8]>, (usize, bool)>,
    other: Vec<(usize, Pattern)>,
}

impl Patterns {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let mut rules = Self::default();
        for (index, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
            let Some(rule) = Pattern::parse(line) else {
                continue;
            };
            let decision = (index, !rule.negated);
            if !rule.anchored && !rule.directories_only {
                match &rule.parts[0] {
                    Part::Literal(name) => {
                        rules.names.insert(name.clone(), decision);
                        continue;
                    }
                    Part::Suffix(ext) if ext.starts_with(b".") && !ext[1..].contains(&b'.') => {
                        rules.extensions.insert(ext[1..].into(), decision);
                        continue;
                    }
                    _ => {}
                }
            }
            rules.other.push((index, rule));
        }
        if rules.names.is_empty() && rules.extensions.is_empty() && rules.other.is_empty() {
            return None;
        }
        Some(rules)
    }

    pub(super) fn ignored(&self, path: &[u8], name: &str, is_dir: bool) -> Option<bool> {
        let exact = self.names.get(name.as_bytes());
        let extension = name
            .rsplit_once('.')
            .and_then(|(_, ext)| self.extensions.get(ext.as_bytes()));
        let indexed = exact.max(extension);
        for (index, rule) in self.other.iter().rev() {
            if indexed.is_some_and(|(winner, _)| winner > index) {
                break;
            }
            if let Some(ignored) = rule.ignored(path, name.as_bytes(), is_dir) {
                return Some(ignored);
            }
        }
        indexed.map(|&(_, ignored)| ignored)
    }
}

struct Pattern {
    negated: bool,
    directories_only: bool,
    anchored: bool,
    parts: Vec<Part>,
}

enum Part {
    Recursive,
    Literal(Box<[u8]>),
    Suffix(Box<[u8]>),
    Glob(Vec<Token>),
}

enum Token {
    Star,
    Any,
    Byte(u8),
    Class(Box<[bool; 256]>),
}

impl Pattern {
    fn parse(line: &str) -> Option<Self> {
        if line.starts_with('#') {
            return None;
        }
        let mut line = line;
        while let Some(trimmed) = line.strip_suffix(' ') {
            if trimmed.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1 {
                break;
            }
            line = trimmed;
        }
        let negated = line.starts_with('!');
        let line = line.strip_prefix('!').unwrap_or(line);
        let directories_only = line.ends_with('/');
        let line = line.strip_suffix('/').unwrap_or(line);
        let anchored = line.contains('/');
        let line = line.strip_prefix('/').unwrap_or(line);
        if line.is_empty() {
            return None;
        }
        let mut parts = Vec::new();
        let mut components = line.split('/').peekable();
        while let Some(mut part) = components.next() {
            if (components.peek().is_some() || directories_only)
                && part.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1
            {
                part = &part[..part.len() - 1];
            }
            parts.push(Part::parse(part.as_bytes())?);
        }
        // A trailing "/**" matches everything *inside* the directory.
        if matches!(parts.last(), Some(Part::Recursive)) && parts.len() > 1 {
            parts.insert(parts.len() - 1, Part::Glob(vec![Token::Star]));
        }
        Some(Self {
            negated,
            directories_only,
            anchored,
            parts,
        })
    }

    fn ignored(&self, path: &[u8], name: &[u8], is_dir: bool) -> Option<bool> {
        if self.directories_only && !is_dir {
            return None;
        }
        let matched = if self.anchored {
            wildcard(
                &self.parts,
                path.split(|&b| b == b'/'),
                |part| matches!(part, Part::Recursive),
                Part::matches,
            )
        } else {
            self.parts[0].matches(name)
        };
        matched.then_some(!self.negated)
    }
}

impl Part {
    fn parse(mut bytes: &[u8]) -> Option<Self> {
        if bytes.len() >= 2 && bytes.iter().all(|&b| b == b'*') {
            return Some(Self::Recursive);
        }
        let suffix = bytes.strip_prefix(b"*");
        if !suffix
            .unwrap_or(bytes)
            .iter()
            .any(|b| matches!(b, b'?' | b'[' | b'*' | b'\\'))
        {
            return Some(match suffix {
                Some(suffix) => Self::Suffix(suffix.into()),
                None => Self::Literal(bytes.into()),
            });
        }
        let mut tokens = Vec::new();
        while let Some((&byte, rest)) = bytes.split_first() {
            bytes = rest;
            tokens.push(match byte {
                b'*' => Token::Star,
                b'?' => Token::Any,
                b'[' => parse_class(&mut bytes)?,
                b'\\' => Token::Byte(bytes.split_off_first().copied()?),
                _ => Token::Byte(byte),
            });
        }
        Some(Self::Glob(tokens))
    }

    fn matches(&self, name: &[u8]) -> bool {
        match self {
            Self::Recursive => true,
            Self::Literal(bytes) => name == &**bytes,
            Self::Suffix(bytes) => name.ends_with(bytes),
            Self::Glob(tokens) => wildcard(
                tokens,
                name.iter().copied(),
                |t| matches!(t, Token::Star),
                |token, byte| match token {
                    Token::Star | Token::Any => true,
                    Token::Byte(expected) => *expected == byte,
                    Token::Class(set) => set[usize::from(byte)],
                },
            ),
        }
    }
}

/// At either level a star consumes zero or more items. Only the most recent
/// star can help after a mismatch. Avoid recursive backtracking and allocations.
fn wildcard<T, I: Iterator + Clone>(
    pattern: &[T],
    mut input: I,
    star: impl Fn(&T) -> bool,
    matches: impl Fn(&T, I::Item) -> bool,
) -> bool {
    let mut retry = None;
    let mut rest = pattern;
    loop {
        if let Some((token, tail)) = rest.split_first() {
            if star(token) {
                if tail.is_empty() {
                    return true;
                }
                retry = Some((tail, input.clone()));
                rest = tail;
                continue;
            }
            if input.next().is_some_and(|item| matches(token, item)) {
                rest = tail;
                continue;
            }
        } else if input.next().is_none() {
            return true;
        }
        let Some((tail, saved)) = &mut retry else {
            return false;
        };
        if saved.next().is_none() {
            return false;
        }
        input = saved.clone();
        rest = tail;
    }
}

fn parse_class(bytes: &mut &[u8]) -> Option<Token> {
    let mut input = *bytes;
    let negate = matches!(input.first(), Some(b'!' | b'^'));
    if negate {
        input = &input[1..];
    }
    let mut set = Box::new([negate; 256]);
    let mut first = true;
    loop {
        if !first && let Some(rest) = input.strip_prefix(b"]") {
            *bytes = rest;
            return Some(Token::Class(set));
        }
        first = false;
        if let Some(rest) = input.strip_prefix(b"[:")
            && let Some(end) = rest.windows(2).position(|w| w == b":]")
        {
            let class: fn(&u8) -> bool = match &rest[..end] {
                b"alnum" => u8::is_ascii_alphanumeric,
                b"alpha" => u8::is_ascii_alphabetic,
                b"blank" => |b| matches!(b, b' ' | b'\t'),
                b"cntrl" => u8::is_ascii_control,
                b"digit" => u8::is_ascii_digit,
                b"graph" => u8::is_ascii_graphic,
                b"lower" => u8::is_ascii_lowercase,
                b"print" => |b| *b == b' ' || b.is_ascii_graphic(),
                b"punct" => u8::is_ascii_punctuation,
                b"space" => |b| *b == 11 || b.is_ascii_whitespace(),
                b"upper" => u8::is_ascii_uppercase,
                b"xdigit" => u8::is_ascii_hexdigit,
                _ => return None,
            };
            for byte in (0..=127).filter(class) {
                set[usize::from(byte)] = !negate;
            }
            input = &rest[end + 2..];
            continue;
        }
        let start = class_byte(&mut input)?;
        set[usize::from(start)] = !negate;
        if input.starts_with(b"-") && !input.starts_with(b"-]") {
            input = &input[1..];
            for byte in start..=class_byte(&mut input)? {
                set[usize::from(byte)] = !negate;
            }
        }
    }
}

fn class_byte(bytes: &mut &[u8]) -> Option<u8> {
    if let Some(rest) = bytes.strip_prefix(b"\\") {
        *bytes = rest;
    }
    bytes.split_off_first().copied()
}

#[cfg(test)]
mod tests {
    use super::Patterns;

    #[test]
    fn git_wildcards_distinguish_components_bytes_and_escapes() {
        // Expected from git check-ignore --no-index, including a malformed
        // class and a recursive component with more than two stars.
        for (rule, path, ignored) in [
            ("src/***/x", "src/x", true),
            ("src/***/x", "src/a/b/x", true),
            ("src/*/x", "src/a/b/x", false),
            ("src/**", "src", false),
            ("src/**", "src/a", true),
            ("src/**/a/**/b", "src/a/x/a/y/b", true),
            ("src/**/a/**/b", "src/x/b", false),
            ("src/**/x", "tmp/src/x", false),
            ("/foo", "a/foo", false),
            (r"src\/a", "src/a", true),
            (r"\!a", "!a", true),
            (r"\#a", "#a", true),
            (r"a\ ", "a ", true),
            ("a  ", "a", true),
            ("a[", "a[", false),
            ("a[[]", "a[", true),
            ("[[:digit:]][!a-z]", "2A", true),
            ("[[:digit:]][!a-z]", "2a", false),
            ("??.rs", "ł.rs", true),
            ("?.rs", "ł.rs", false),
            ("*.tmp\n!keep.tmp\nk*.tmp", "keep.tmp", true),
            ("k*.tmp\n*.tmp\n!keep.tmp", "keep.tmp", false),
            ("!keep.tmp\nk*.tmp\n*.tmp", "keep.tmp", true),
        ] {
            let name = path.rsplit('/').next().unwrap();
            let matched =
                Patterns::parse(rule).and_then(|rules| rules.ignored(path.as_bytes(), name, false));
            assert_eq!(matched == Some(true), ignored, "{rule:?} against {path:?}");
        }
    }
}
