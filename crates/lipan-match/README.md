# lipan-match

Rank command names, paths and other short labels with a dependency-free Rust
matcher. It runs on native targets and WebAssembly and forbids unsafe code.

Install it with `cargo add lipan-match`. See the [API documentation](https://docs.rs/lipan-match) for the full set of matching options.

For a fixed collection, prepare the labels once. Each search returns every
match in descending score order, breaking ties in source order.

```rust
use lipan_match::{Matcher, SearchIndex};

let mut commands = SearchIndex::new(["Close", "Open file", "Open folder"]);
assert_eq!(commands.search(Matcher::fuzzy("op")).len(), 2);
let first = commands.search(Matcher::fuzzy("opf"))[0];
assert_eq!(commands.get(first.index).unwrap().as_str(), "Open file");
```

The index retains one complete result set. It rechecks only those rows when
the new query can only narrow the search. Deletions, changes in case or accent
handling and edits to exclusions can bring rows back. These trigger a full
search. Rebuild the index when the labels change.

For a stream of rows, reuse a matcher and a highlight buffer. Positions count
Unicode scalar values in the original string, starting at zero.

```rust
use lipan_match::Matcher;

let mut matcher = Matcher::fuzzy("strasse");
let mut hits = Vec::new();
assert!(matcher.indices("Straße", &mut hits).is_some());
assert_eq!(hits, [0, 1, 2, 3, 4, 5]);
assert_eq!(matcher.indices("Road", &mut hits), None);
assert!(hits.is_empty());
```

- Separate terms with spaces. Every term must match in the same field.
  Escape a space with `\ `. Uppercase letters make a term case-sensitive.
- Plain queries fold common Latin and Greek accents. Accented terms keep
  their accents. Folding supports common decomposed forms, ligatures and
  case expansions. It covers a subset of Unicode normalization.
- Use `Matcher::new` to configure case, accents, substring or exact matching.
  `Matcher::explorer` also understands `^prefix`, `suffix$`, `^exact$`,
  `'substring` and `!exclude`. Scores are meaningful within one query.
- With `Matcher::fuzzy("serach").typo_tolerance(true)`, a positive fuzzy
  term of 4–64 folded characters may match a contiguous span with a single
  substitution, adjacent swap or extra query character. A missing letter
  already works through ordinary subsequence matching. Ordinary matches
  receive higher scores. Typo tolerance is off by default.

## License

Use this crate under either the [MIT license](LICENSE-MIT) or the
[Apache License, Version 2.0](LICENSE-APACHE), at your option.
