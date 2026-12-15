//! Fold query and candidate text alike. Record the original scalar positions
//! only when composition, ignored marks or expansions change the offsets.

use super::Term;

#[derive(Debug, Default)]
pub(super) struct Scratch {
    pub(super) chars: Vec<char>,
    // Folding loses case transitions. Allocate only for labels that have one.
    pub(super) initials: Vec<u64>,
    pub(super) positions: Vec<u32>,
}

impl Scratch {
    pub(super) fn prepare(&mut self, field: &str, term: &Term) {
        self.fold(field, term.ignore_case, term.normalize);
    }

    pub(super) fn fold(&mut self, field: &str, ignore_case: bool, normalize: bool) {
        self.chars.clear();
        self.positions.clear();
        self.initials.clear();
        let mut previous = ' ';
        for (i, mut c) in field.chars().enumerate() {
            if ignore_case && c.is_uppercase() && previous.is_lowercase() {
                let pos = self.chars.len();
                self.initials.resize(pos / 64 + 1, 0);
                self.initials[pos / 64] |= 1 << (pos % 64);
            }
            if !is_accent(c) {
                previous = c;
            }
            if !c.is_ascii() {
                if is_accent(c)
                    && let Some(base) = self.chars.last_mut()
                {
                    let composed = compose(*base, c, normalize, ignore_case);
                    if let Some(letter) = composed {
                        *base = letter;
                        if self.positions.is_empty() {
                            self.positions.extend(0..i as u32);
                        }
                        continue;
                    }
                }
                if let Some(expanded) = expansion(c, ignore_case, normalize) {
                    if self.positions.is_empty() {
                        self.positions.extend(0..i as u32);
                    }
                    self.chars.extend(expanded.chars());
                    self.positions
                        .extend(std::iter::repeat_n(i as u32, expanded.len()));
                    continue;
                }
                if normalize {
                    c = strip_accent(c);
                }
            }
            if !self.positions.is_empty() {
                self.positions.push(i as u32);
            }
            self.chars.push(if ignore_case { fold(c) } else { c });
        }
    }

    pub(super) fn remap(&self, hits: &mut [u32]) {
        if !self.positions.is_empty() {
            for i in hits {
                *i = self.positions[*i as usize];
            }
        }
    }
}

// Expansions here are ASCII: one output position per byte.
fn expansion(c: char, ignore_case: bool, normalize: bool) -> Option<&'static str> {
    match c {
        'ß' | 'ẞ' if ignore_case => Some("ss"),
        'æ' | 'Æ' if normalize => Some(if ignore_case || c == 'æ' { "ae" } else { "AE" }),
        'œ' | 'Œ' if normalize => Some(if ignore_case || c == 'œ' { "oe" } else { "OE" }),
        'ﬀ' if ignore_case => Some("ff"),
        'ﬁ' if ignore_case => Some("fi"),
        'ﬂ' if ignore_case => Some("fl"),
        'ﬃ' if ignore_case => Some("ffi"),
        'ﬄ' if ignore_case => Some("ffl"),
        'ﬅ' | 'ﬆ' if ignore_case => Some("st"),
        _ => None,
    }
}

// Common decomposed Latin and Greek forms. Unknown combinations remain
// separate in accent-sensitive searches. This is intentionally not full NFC.
fn compose(base: char, mark: char, normalize: bool, ignore_case: bool) -> Option<char> {
    // The breve here distinguishes a separate letter even during smart
    // accent folding. Handle it before ignoring decorative marks.
    match (base, mark) {
        ('и', '\u{306}') => return Some('й'),
        ('И', '\u{306}') => return Some('Й'),
        _ if normalize => return Some(base),
        _ => {}
    }
    if mark == '\u{307}' && (base == 'I' || (ignore_case && base == 'i')) {
        return Some('İ');
    }
    // A lower combining class can put a dot below before the circumflex
    // or breve in decomposed text, for example e + dot + circumflex = ệ.
    let (bases, letters) = match mark {
        '\u{300}' => ("aeinouwyâêôăơưü", "àèìǹòùẁỳầềồằờừǜ"),
        '\u{301}' => (
            "acegiklmnoprsuwyzâêôăơưåæøαεηιουωϊϋçü",
            "áćéǵíḱĺḿńóṕŕśúẃýźấếốắớứǻǽǿάέήίόύώΐΰḉǘ",
        ),
        '\u{302}' => ("aceghijosuwyzạẹọ", "âĉêĝĥîĵôŝûŵŷẑậệộ"),
        '\u{303}' => ("aeinouvyâêôăơư", "ãẽĩñõũṽỹẫễỗẵỡữ"),
        '\u{304}' => ("aeiouyæäöüḷṛ", "āēīōūȳǣǟȫǖḹṝ"),
        '\u{306}' => ("aegiouạ", "ăĕğĭŏŭặ"),
        '\u{307}' => ("abcdefghmnoprstwxyz", "ȧḃċḋėḟġḣṁṅȯṗṙṡṫẇẋẏż"),
        '\u{308}' => ("aehiotuwxyιυе", "äëḧïöẗüẅẍÿϊϋё"),
        '\u{309}' => ("aeiouyâêôăơư", "ảẻỉỏủỷẩểổẳởử"),
        '\u{30a}' => ("auwy", "åůẘẙ"),
        '\u{30b}' => ("ou", "őű"),
        '\u{30c}' => ("acdeghijklnorstuzü", "ǎčďěǧȟǐǰǩľňǒřšťǔžǚ"),
        '\u{31b}' => ("ou", "ơư"),
        '\u{323}' => ("abdehiklmnorstuvwyzâêôăơư", "ạḅḍẹḥịḳḷṃṇọṛṣṭụṿẉỵẓậệộặợự"),
        '\u{326}' => ("st", "șț"),
        '\u{327}' => ("cdeghklnrst", "çḑȩģḩķļņŗşţ"),
        '\u{328}' => ("aeiou", "ąęįǫų"),
        _ => return None,
    };
    let lower = fold(base);
    let (_, composed) = bases
        .chars()
        .zip(letters.chars())
        .find(|&(c, _)| c == lower)?;
    if base.is_uppercase() {
        let mut upper = composed.to_uppercase();
        let c = upper.next()?;
        upper.next().is_none().then_some(c)
    } else {
        Some(composed)
    }
}

fn fold(c: char) -> char {
    match c {
        // Use the same scalar for İ and folded i + dot. Taking just the
        // first result of to_lowercase would silently drop the dot.
        'İ' => 'İ',
        'ς' => 'σ',
        'ſ' => 's',
        c if c.is_ascii() => c.to_ascii_lowercase(),
        _ => c.to_lowercase().next().unwrap_or(c),
    }
}

pub(super) fn is_accent(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036f}')
}

// Preserve case while folding common Latin strokes, Greek tones and accents.
pub(super) fn strip_accent(c: char) -> char {
    if !matches!(c, '\u{c0}'..='\u{24f}' | '\u{386}'..='\u{4ff}' | '\u{1e00}'..='\u{1eff}') {
        return c;
    }
    let base = match fold(c) {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' | 'ǎ' | 'ǟ' | 'ǡ' | 'ǻ' | 'ȁ' | 'ȃ'
        | 'ȧ' | 'ạ' | 'ả' | 'ấ' | 'ầ' | 'ẩ' | 'ẫ' | 'ậ' | 'ắ' | 'ằ' | 'ẳ' | 'ẵ' | 'ặ' => {
            'a'
        }
        'ḃ' | 'ḅ' | 'ḇ' => 'b',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' | 'ḉ' => 'c',
        'ď' | 'đ' | 'ḋ' | 'ḍ' | 'ḏ' | 'ḑ' | 'ḓ' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' | 'ȅ' | 'ȇ' | 'ẹ' | 'ẻ' | 'ẽ' | 'ế'
        | 'ề' | 'ể' | 'ễ' | 'ệ' => 'e',
        'ḟ' => 'f',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' | 'ǧ' | 'ǵ' | 'ḡ' => 'g',
        'ĥ' | 'ħ' | 'ȟ' | 'ḣ' | 'ḥ' | 'ḧ' | 'ḩ' | 'ḫ' => 'h',
        'İ' | 'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' | 'ǐ' | 'ȉ' | 'ȋ' | 'ỉ' | 'ị' => {
            'i'
        }
        'ĵ' | 'ǰ' => 'j',
        'ķ' | 'ǩ' | 'ḱ' | 'ḳ' | 'ḵ' => 'k',
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' | 'ḷ' | 'ḹ' | 'ḻ' | 'ḽ' => 'l',
        'ḿ' | 'ṁ' | 'ṃ' => 'm',
        'ñ' | 'ń' | 'ņ' | 'ň' | 'ǹ' | 'ṅ' | 'ṇ' | 'ṉ' | 'ṋ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' | 'ơ' | 'ǒ' | 'ǫ' | 'ǭ' | 'ǿ' | 'ȍ'
        | 'ȏ' | 'ȫ' | 'ȭ' | 'ȯ' | 'ȱ' | 'ọ' | 'ỏ' | 'ố' | 'ồ' | 'ổ' | 'ỗ' | 'ộ' | 'ớ' | 'ờ'
        | 'ở' | 'ỡ' | 'ợ' => 'o',
        'ṕ' | 'ṗ' => 'p',
        'ŕ' | 'ŗ' | 'ř' | 'ȑ' | 'ȓ' | 'ṙ' | 'ṛ' | 'ṝ' | 'ṟ' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' | 'ṡ' | 'ṣ' | 'ṥ' | 'ṧ' | 'ṩ' => 's',
        'ţ' | 'ť' | 'ŧ' | 'ț' | 'ṫ' | 'ṭ' | 'ṯ' | 'ṱ' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' | 'ư' | 'ǔ' | 'ǖ' | 'ǘ' | 'ǚ'
        | 'ǜ' | 'ȕ' | 'ȗ' | 'ụ' | 'ủ' | 'ứ' | 'ừ' | 'ử' | 'ữ' | 'ự' => 'u',
        'ṽ' | 'ṿ' => 'v',
        'ŵ' | 'ẁ' | 'ẃ' | 'ẅ' | 'ẇ' | 'ẉ' => 'w',
        'ẋ' | 'ẍ' => 'x',
        'ý' | 'ÿ' | 'ŷ' | 'ȳ' | 'ẏ' | 'ỳ' | 'ỵ' | 'ỷ' | 'ỹ' => 'y',
        'ź' | 'ż' | 'ž' | 'ẑ' | 'ẓ' | 'ẕ' => 'z',
        'ά' => 'α',
        'έ' => 'ε',
        'ή' => 'η',
        'ί' | 'ϊ' | 'ΐ' => 'ι',
        'ό' => 'ο',
        'ΰ' | 'ϋ' | 'ύ' => 'υ',
        'ώ' => 'ω',
        'ё' => 'е',
        _ => return c,
    };
    if c.is_uppercase() {
        base.to_uppercase().next().unwrap_or(base)
    } else {
        base
    }
}

#[cfg(test)]
mod tests {
    use crate::{CaseMatching, MatchMode, Matcher, Normalization};

    #[test]
    fn composed_and_decomposed_accents_keep_offsets_and_distinctions() {
        let mut hits = vec![];
        for norm in [Normalization::Smart, Normalization::Never] {
            for (query, field, expected) in [
                ("école", "E\u{301}cole", &[0, 2, 3, 4, 5][..]),
                ("e\u{301}cole", "École", &[0, 1, 2, 3, 4]),
                ("żółć", "Z\u{307}O\u{301}ŁC\u{301}", &[0, 2, 4, 5]),
                ("άλφα", "Α\u{301}ΛΦΑ", &[0, 2, 3, 4]),
                ("йод", "И\u{306}од", &[0, 2, 3]),
                ("İzmir", "I\u{307}zmir", &[0, 2, 3, 4, 5]),
                ("Việt", "Vie\u{323}\u{302}t", &[0, 1, 2, 5]),
                ("ặ", "A\u{323}\u{306}", &[0]),
            ] {
                let mut m = Matcher::new(query, MatchMode::Exact, CaseMatching::Ignore, norm);
                assert!(m.indices(field, &mut hits).is_some(), "{field}");
                assert_eq!(hits, expected);
            }
            let mut m = Matcher::new("école", MatchMode::Exact, CaseMatching::Ignore, norm);
            assert!(m.indices("ecole", &mut hits).is_none());
            assert!(m.indices("e\u{300}cole", &mut hits).is_none());
        }
    }

    #[test]
    fn case_folding_preserves_explicit_dots_and_cyrillic_breves() {
        let mut hits = vec![];
        for (query, field, norm) in [
            ("İ", "I", Normalization::Smart),
            ("i", "İ", Normalization::Never),
            ("и", "И\u{306}", Normalization::Smart),
            ("й", "И", Normalization::Smart),
        ] {
            let mut m = Matcher::new(query, MatchMode::Exact, CaseMatching::Ignore, norm);
            assert!(m.indices(field, &mut hits).is_none(), "{query} in {field}");
        }
        let mut m = Matcher::new(
            "i",
            MatchMode::Exact,
            CaseMatching::Ignore,
            Normalization::Smart,
        );
        assert!(m.indices("İ", &mut hits).is_some());
        assert!(m.indices("I\u{307}", &mut hits).is_some());
    }

    #[test]
    fn expansions_report_each_original_character_once() {
        let mut hits = vec![];
        for (query, field, expected) in [
            ("strasse", "猫 Straße", &[2, 3, 4, 5, 6, 7][..]),
            ("straße", "STRASSE", &[0, 1, 2, 3, 4, 5, 6]),
            ("office", "oﬃce", &[0, 1, 2, 3]),
            ("oeuvre", "Œuvre", &[0, 1, 2, 3, 4]),
            ("cafeaex", "Cafe\u{301}æx", &[0, 1, 2, 3, 5, 6]),
            ("κοσμος", "ΚΌΣΜΟΣ", &[0, 1, 2, 3, 4, 5]),
        ] {
            let mut m = Matcher::new(
                query,
                MatchMode::Fuzzy,
                CaseMatching::Smart,
                Normalization::Smart,
            );
            assert!(m.indices(field, &mut hits).is_some(), "{field}");
            assert_eq!(hits, expected, "{field}");
            assert!(m.indices(query, &mut hits).is_some());
            assert_eq!(hits.len(), query.chars().count());
        }
    }

    #[test]
    fn strict_terms_keep_case_and_accents() {
        let mut hits = vec![];
        for (query, field) in [
            ("strasse", "straße"),
            ("SS", "ẞ"),
            ("é", "E\u{301}"),
            ("a", "a\u{301}"),
            ("ο", "ό"),
        ] {
            let mut m = Matcher::new(
                query,
                MatchMode::Substring,
                CaseMatching::Respect,
                Normalization::Never,
            );
            assert!(m.indices(field, &mut hits).is_none(), "{query} in {field}");
        }
    }
}
