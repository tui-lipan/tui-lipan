//! Git-style wildcards match bytes, with a second layer for whole path components.

use std::collections::HashMap;

const MAX_BRACE_EXPANSIONS: usize = 256;
const MAX_BRACE_DEPTH: usize = 32;
const MAX_BRACE_BYTES: usize = 64 * 1024;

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
        Self::parse_rules(text, false)
    }

    pub(super) fn parse_ignore(text: &str) -> Option<Self> {
        Self::parse_rules(text, true)
    }

    fn parse_rules(text: &str, expand: bool) -> Option<Self> {
        let mut rules = Self::default();
        for (index, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
            let Some(prepared) = prepare_line(line) else {
                continue;
            };
            if expand
                && prepared
                    .body
                    .as_bytes()
                    .iter()
                    .any(|&b| matches!(b, b'{' | b'}'))
            {
                let Some(expanded) = expand_braces(prepared.body) else {
                    continue;
                };
                for branch in expanded {
                    if let Some(rule) = Pattern::parse_components(
                        &branch,
                        prepared.negated,
                        prepared.directories_only,
                        prepared.anchored,
                    ) {
                        rules.push(index, rule);
                    }
                }
            } else if let Some(rule) = Pattern::parse_components(
                prepared.body,
                prepared.negated,
                prepared.directories_only,
                prepared.anchored,
            ) {
                rules.push(index, rule);
            }
        }
        if rules.names.is_empty() && rules.extensions.is_empty() && rules.other.is_empty() {
            return None;
        }
        Some(rules)
    }

    fn push(&mut self, index: usize, rule: Pattern) {
        let decision = (index, !rule.negated);
        if !rule.anchored && !rule.directories_only {
            match &rule.parts[0] {
                Part::Literal(name) => {
                    self.names.insert(name.clone(), decision);
                    return;
                }
                Part::Suffix(ext) if ext.starts_with(b".") && !ext[1..].contains(&b'.') => {
                    self.extensions.insert(ext[1..].into(), decision);
                    return;
                }
                _ => {}
            }
        }
        self.other.push((index, rule));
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

struct PreparedLine<'a> {
    negated: bool,
    directories_only: bool,
    anchored: bool,
    body: &'a str,
}

/// Resolve comments, trailing spaces, negation, directory-only matching and
/// anchoring before brace expansion so mixed-path alternatives keep one rule's
/// anchoring (for example `{dist,packages/*/dist}/` stays anchored to root).
fn prepare_line(line: &str) -> Option<PreparedLine<'_>> {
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
    let body = line.strip_prefix('/').unwrap_or(line);
    (!body.is_empty()).then_some(PreparedLine {
        negated,
        directories_only,
        anchored,
        body,
    })
}

impl Pattern {
    fn parse_components(
        line: &str,
        negated: bool,
        directories_only: bool,
        anchored: bool,
    ) -> Option<Self> {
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

/// Expand `.ignore` brace alternation groups (`{a,b}`) while preserving
/// character classes and backslash escapes for downstream glob parsing.
fn expand_braces(input: &str) -> Option<Vec<String>> {
    let mut pos = 0;
    let expanded = expand_seq(input, &mut pos, 0)?;
    (pos == input.len()).then_some(expanded)
}

fn expand_seq(input: &str, pos: &mut usize, depth: usize) -> Option<Vec<String>> {
    let bytes = input.as_bytes();
    let mut results = vec![String::new()];
    let mut total_bytes = 0usize;
    let mut text_start = *pos;
    while *pos < bytes.len() {
        match bytes[*pos] {
            b'\\' => {
                *pos += 1;
                if let Some(ch) = input[*pos..].chars().next() {
                    *pos += ch.len_utf8();
                }
            }
            b'[' => *pos = skip_class(input, *pos),
            b'{' => {
                flush_text(&mut results, &mut total_bytes, &input[text_start..*pos])?;
                *pos += 1;
                let alts = expand_group(input, pos, depth + 1)?;
                results = combine(results, &alts, &mut total_bytes)?;
                text_start = *pos;
            }
            b',' | b'}' if depth > 0 => break,
            b'}' => return None,
            _ => *pos += 1,
        }
    }
    flush_text(&mut results, &mut total_bytes, &input[text_start..*pos])?;
    Some(results)
}

fn expand_group(input: &str, pos: &mut usize, depth: usize) -> Option<Vec<String>> {
    if depth > MAX_BRACE_DEPTH {
        return None;
    }
    let bytes = input.as_bytes();
    let mut alts = Vec::new();
    let mut alt_bytes = 0usize;
    loop {
        let branch = expand_seq(input, pos, depth)?;
        if alts.len().checked_add(branch.len())? > MAX_BRACE_EXPANSIONS {
            return None;
        }
        for entry in branch {
            alt_bytes = alt_bytes.checked_add(entry.len())?;
            if alt_bytes > MAX_BRACE_BYTES {
                return None;
            }
            alts.push(entry);
        }
        match bytes.get(*pos) {
            Some(b',') => *pos += 1,
            Some(b'}') => {
                *pos += 1;
                return Some(alts);
            }
            _ => return None,
        }
    }
}

fn flush_text(results: &mut [String], total_bytes: &mut usize, slice: &str) -> Option<()> {
    if slice.is_empty() {
        return Some(());
    }
    let added = slice.len().checked_mul(results.len())?;
    let next = total_bytes.checked_add(added)?;
    if next > MAX_BRACE_BYTES {
        return None;
    }
    for entry in results {
        entry.push_str(slice);
    }
    *total_bytes = next;
    Some(())
}

fn combine(
    mut prefixes: Vec<String>,
    alts: &[String],
    total_bytes: &mut usize,
) -> Option<Vec<String>> {
    if let [only] = alts {
        flush_text(&mut prefixes, total_bytes, only)?;
        return Some(prefixes);
    }
    let count = prefixes.len().checked_mul(alts.len())?;
    if count > MAX_BRACE_EXPANSIONS {
        return None;
    }
    let alts_bytes = alts
        .iter()
        .try_fold(0usize, |acc, alt| acc.checked_add(alt.len()))?;
    let next_bytes = total_bytes
        .checked_mul(alts.len())?
        .checked_add(alts_bytes.checked_mul(prefixes.len())?)?;
    if next_bytes > MAX_BRACE_BYTES {
        return None;
    }
    let mut combined = Vec::with_capacity(count);
    for prefix in &prefixes {
        for alt in alts {
            let mut entry = String::with_capacity(prefix.len() + alt.len());
            entry.push_str(prefix);
            entry.push_str(alt);
            combined.push(entry);
        }
    }
    *total_bytes = next_bytes;
    Some(combined)
}

fn skip_class(input: &str, start: usize) -> usize {
    let bytes = input.as_bytes();
    let mut i = start + 1;
    if matches!(bytes.get(i), Some(b'!' | b'^')) {
        i += 1;
    }
    let mut first = true;
    while i < bytes.len() {
        if !first && bytes[i] == b']' {
            return i + 1;
        }
        first = false;
        if let Some(rest) = bytes[i..].strip_prefix(b"[:")
            && let Some(end) = rest.windows(2).position(|w| w == b":]")
        {
            i += 2 + end + 2;
            continue;
        }
        if bytes[i] == b'\\' {
            i += 1;
            if let Some(ch) = input[i..].chars().next() {
                i += ch.len_utf8();
            }
            continue;
        }
        i += 1;
    }
    bytes.len()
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

    #[test]
    fn ignore_brace_expansion_handles_alternates_escapes_classes_and_caps() {
        for (rule, path, is_dir, ignored) in [
            ("*.{log,tmp}", "app.log", false, true),
            ("*.{log,tmp}", "nested/app.tmp", false, true),
            ("*.{log,tmp}", "app.txt", false, false),
            ("*.{log,tmp}", "app.{log,tmp}", false, false),
            ("{dist,build,coverage}/", "dist", true, true),
            ("{dist,build,coverage}/", "sub/build", true, true),
            ("{dist,build,coverage}/", "coverage", true, true),
            ("{dist,build,coverage}/", "dist", false, false),
            ("/{dist,build}/", "dist", true, true),
            ("/{dist,build}/", "sub/dist", true, false),
            ("{dist,packages/*/dist}/", "dist", true, true),
            ("{dist,packages/*/dist}/", "packages/foo/dist", true, true),
            ("{dist,packages/*/dist}/", "src/dist", true, false),
            ("{dist,packages/*/dist}/", "dist", false, false),
            ("{a,b/c}", "a", false, true),
            ("{a,b/c}", "b/c", false, true),
            ("{a,b/c}", "sub/a", false, false),
            ("{a,b/c}", "sub/b/c", false, false),
            ("{*.log,sub/*.tmp}", "a.log", false, true),
            ("{*.log,sub/*.tmp}", "sub/b.log", false, false),
            ("{*.log,sub/*.tmp}", "sub/c.tmp", false, true),
            ("{*.log,sub/*.tmp}", "deep/sub/c.tmp", false, false),
            ("{/dist,build}/", "dist", true, false),
            ("{/dist,build}/", "build", true, true),
            ("{/dist,build}/", "sub/build", true, false),
            ("{dist/,packages/*/dist/}", "dist", true, false),
            ("{dist/,packages/*/dist/}", "packages/foo/dist", true, false),
            ("{dist/,file}", "dist", true, false),
            ("{dist/,file}", "file", false, true),
            ("{dist/,file}", "sub/file", false, false),
            ("*\n!{dist,packages/*/dist}/", "dist", true, false),
            (
                "*\n!{dist,packages/*/dist}/",
                "packages/foo/dist",
                true,
                false,
            ),
            ("*\n!{dist,packages/*/dist}/", "src/dist", true, true),
            ("*\n!{dist,packages/*/dist}/", "dist", false, true),
            ("a[/]b", "a/b", false, false),
            ("src/{a,b/c}", "src/a", false, true),
            ("src/{a,b/c}", "src/b/c", false, true),
            ("src/{a,b/c}", "other/src/a", false, false),
            ("{a,b}/**", "a/x", false, true),
            ("{a,b}/**", "a", true, false),
            ("{a,b}.{c,d}", "a.c", false, true),
            ("{a,b}.{c,d}", "b.d", false, true),
            ("{a,b}.{c,d}", "a.e", false, false),
            ("{a,{b,c}}", "a", false, true),
            ("{a,{b,c}}", "b", false, true),
            ("{a,{b,c}}", "c", false, true),
            ("{a,{b,c}}", "d", false, false),
            ("foo{,.bak}", "foo", false, true),
            ("foo{,.bak}", "foo.bak", false, true),
            ("foo{,.bak}", "foo.txt", false, false),
            ("{a}", "a", false, true),
            ("{a}", "{a}", false, false),
            ("{}", "{}", false, false),
            ("*\n!*.{rs,md}", "lib.rs", false, false),
            ("*\n!*.{rs,md}", "README.md", false, false),
            ("*\n!*.{rs,md}", "notes.txt", false, true),
            ("*.{log,tmp}\n!keep.log", "keep.log", false, false),
            ("*.{log,tmp}\n!keep.log", "drop.log", false, true),
            ("{!a,#b}", "!a", false, true),
            ("{!a,#b}", "#b", false, true),
            ("{!a,#b}", "a", false, false),
            (r"\{a,b\}", "{a,b}", false, true),
            (r"\{a,b\}", "a", false, false),
            (r"{a\,b,c}", "a,b", false, true),
            (r"{a\,b,c}", "c", false, true),
            (r"{a\,b,c}", "a", false, false),
            (r"\\{a,b}", r"\a", false, true),
            (r"\\{a,b}", r"\b", false, true),
            ("[{,}]", "{", false, true),
            ("[{,}]", ",", false, true),
            ("[{,}]", "}", false, true),
            ("[{,}]", "a", false, false),
            ("{a[b,c]d,e}", "abd", false, true),
            ("{a[b,c]d,e}", "a,d", false, true),
            ("{a[b,c]d,e}", "e", false, true),
            (r"[\}]{a,b}", "}a", false, true),
            ("foo,bar.{log,tmp}", "foo,bar.log", false, true),
            ("ł{a,b}", "ła", false, true),
            (r"\ł{a,b}", "łb", false, true),
            ("{a,b", "{a,b", false, false),
            ("{a,b", "a", false, false),
            ("a}b", "a}b", false, false),
            ("{a,b\nvalid.tmp", "valid.tmp", false, true),
        ] {
            let name = path.rsplit('/').next().unwrap();
            let matched = Patterns::parse_ignore(rule)
                .and_then(|rules| rules.ignored(path.as_bytes(), name, is_dir));
            assert_eq!(
                matched == Some(true),
                ignored,
                "{rule:?} against {path:?} (is_dir={is_dir})"
            );
        }

        // Exact cap (2^8 = 256) expands; exponential blowup, deep nesting, and
        // huge expanded byte counts are rejected without breaking other rules.
        let at_cap = "{a,b}".repeat(8);
        let parsed = Patterns::parse_ignore(&at_cap).expect("256 expansions should succeed");
        assert_eq!(parsed.ignored(b"aaaaaaaa", "aaaaaaaa", false), Some(true));
        assert_eq!(parsed.ignored(b"bbbbbbbb", "bbbbbbbb", false), Some(true));

        let fanout_bomb = format!("{}\nkeep.tmp", "{a,b}".repeat(10));
        let rules = Patterns::parse_ignore(&fanout_bomb).expect("sibling rule survives bomb");
        assert_eq!(rules.ignored(b"aaaaaaaaaa", "aaaaaaaaaa", false), None);
        assert_eq!(rules.ignored(b"keep.tmp", "keep.tmp", false), Some(true));

        let depth_bomb = format!("{}a{}", "{".repeat(64), "}".repeat(64));
        assert!(Patterns::parse_ignore(&depth_bomb).is_none());

        let byte_bomb = format!("{}{{a,b}}{{c,d}}", "x".repeat(20_000));
        assert!(Patterns::parse_ignore(&byte_bomb).is_none());
    }

    #[test]
    fn gitignore_keeps_braces_and_commas_literal() {
        for (rule, path, is_dir, ignored) in [
            ("*.{log,tmp}", "app.log", false, false),
            ("*.{log,tmp}", "app.tmp", false, false),
            ("*.{log,tmp}", "app.{log,tmp}", false, true),
            ("{dist,build}/", "dist", true, false),
            ("{dist,build}/", "{dist,build}", true, true),
            ("{a,b", "{a,b", false, true),
            ("a}b", "a}b", false, true),
        ] {
            let name = path.rsplit('/').next().unwrap();
            let matched = Patterns::parse(rule)
                .and_then(|rules| rules.ignored(path.as_bytes(), name, is_dir));
            assert_eq!(
                matched == Some(true),
                ignored,
                "{rule:?} against {path:?} (is_dir={is_dir})"
            );
        }
    }
}
