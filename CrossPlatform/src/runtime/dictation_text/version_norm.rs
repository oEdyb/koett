//! Writes spoken model versions the way people type them: "Opus five point
//! five" becomes "Opus 5.5". Only numbers right after a known model name (or
//! "version") change, so ordinary numbers and prose stay as spoken.

/// How a family's name and version join in writing.
#[derive(Clone, Copy)]
enum Joiner {
    Space,
    Hyphen,
    Glued,
}

impl Joiner {
    fn as_str(self) -> &'static str {
        match self {
            Self::Space => " ",
            Self::Hyphen => "-",
            Self::Glued => "",
        }
    }
}

/// Which already-written number forms a family's version may take.
#[derive(Clone, Copy)]
enum Literals {
    /// Only "two point zero": a bare "version 10" is an ordinary number.
    SpokenOnly,
    /// "6.2" is a version; "70" stays a number ("Llama 70").
    Decimal,
    /// Also "55" as "5.5": these families only have single-digit majors.
    DecimalOrTwoDigits,
}

struct Family {
    spoken: &'static str,
    written: &'static str,
    joiner: Joiner,
    literals: Literals,
}

const FAMILIES: [Family; 10] = [
    family("opus", "Opus", Joiner::Space, Literals::DecimalOrTwoDigits),
    family(
        "sonnet",
        "Sonnet",
        Joiner::Space,
        Literals::DecimalOrTwoDigits,
    ),
    family(
        "haiku",
        "Haiku",
        Joiner::Space,
        Literals::DecimalOrTwoDigits,
    ),
    family(
        "fable",
        "Fable",
        Joiner::Space,
        Literals::DecimalOrTwoDigits,
    ),
    family("gpt", "GPT", Joiner::Hyphen, Literals::DecimalOrTwoDigits),
    family("qwen", "Qwen", Joiner::Space, Literals::DecimalOrTwoDigits),
    family(
        "gemini",
        "Gemini",
        Joiner::Space,
        Literals::DecimalOrTwoDigits,
    ),
    family("claude", "Claude", Joiner::Space, Literals::Decimal),
    family("llama", "Llama", Joiner::Space, Literals::Decimal),
    family("version", "v", Joiner::Glued, Literals::SpokenOnly),
];

const fn family(
    spoken: &'static str,
    written: &'static str,
    joiner: Joiner,
    literals: Literals,
) -> Family {
    Family {
        spoken,
        written,
        joiner,
        literals,
    }
}

const DIGIT_WORDS: [(&str, &str); 10] = [
    ("zero", "0"),
    ("one", "1"),
    ("two", "2"),
    ("three", "3"),
    ("four", "4"),
    ("five", "5"),
    ("six", "6"),
    ("seven", "7"),
    ("eight", "8"),
    ("nine", "9"),
];

/// One whitespace-separated word, split into its punctuation and the space after it.
struct Token<'a> {
    lead: &'a str,
    core: &'a str,
    trail: &'a str,
    gap: &'a str,
}

impl Token<'_> {
    fn push_to(&self, out: &mut String) {
        out.push_str(self.lead);
        out.push_str(self.core);
        out.push_str(self.trail);
        out.push_str(self.gap);
    }
}

struct Version {
    text: String,
    tokens: usize,
}

pub fn normalize_versions(text: &str) -> String {
    let (leading, tokens) = tokenize(text);
    let mut out = String::with_capacity(text.len());
    out.push_str(leading);
    let mut index = 0;
    while index < tokens.len() {
        match rewrite_at(&tokens[index..]) {
            Some((written, consumed)) => {
                out.push_str(&written);
                index += consumed;
            }
            None => {
                tokens[index].push_to(&mut out);
                index += 1;
            }
        }
    }
    out
}

fn rewrite_at(tokens: &[Token<'_>]) -> Option<(String, usize)> {
    let (name, rest) = tokens.split_first()?;
    if !name.trail.is_empty() {
        return None;
    }
    let family = FAMILIES
        .iter()
        .find(|family| name.core.eq_ignore_ascii_case(family.spoken))?;
    let version = spoken_version(rest).or_else(|| literal_version(family.literals, rest))?;
    let last = &rest[version.tokens - 1];
    let written = format!(
        "{}{}{}{}{}{}",
        name.lead,
        family.written,
        family.joiner.as_str(),
        version.text,
        last.trail,
        last.gap
    );
    Some((written, version.tokens + 1))
}

/// "five point five", "5 point 5", "one point two point three".
fn spoken_version(tokens: &[Token<'_>]) -> Option<Version> {
    let mut parts = vec![digit(tokens.first()?.core)?];
    let mut used = 1;
    while let [part_end, point, next, ..] = &tokens[used - 1..]
        && part_end.trail.is_empty()
        && point.trail.is_empty()
        && point.lead.is_empty()
        && point.core.eq_ignore_ascii_case("point")
        && next.lead.is_empty()
        && let Some(part) = digit(next.core)
    {
        parts.push(part);
        used += 2;
    }
    (parts.len() >= 2).then(|| Version {
        text: parts.join("."),
        tokens: used,
    })
}

fn literal_version(literals: Literals, tokens: &[Token<'_>]) -> Option<Version> {
    let token = tokens.first()?;
    if !token.lead.is_empty() {
        return None;
    }
    let text = match literals {
        Literals::SpokenOnly => None,
        Literals::Decimal => decimal(token.core),
        Literals::DecimalOrTwoDigits => decimal(token.core).or_else(|| two_digits(token.core)),
    }?;
    Some(Version { text, tokens: 1 })
}

fn digit(word: &str) -> Option<String> {
    if (1..=2).contains(&word.len()) && word.bytes().all(|byte| byte.is_ascii_digit()) {
        return Some(word.to_string());
    }
    DIGIT_WORDS
        .iter()
        .find(|(spoken, _)| word.eq_ignore_ascii_case(spoken))
        .map(|(_, written)| written.to_string())
}

fn decimal(word: &str) -> Option<String> {
    let parts: Vec<&str> = word.split('.').collect();
    let is_decimal = parts.len() >= 2
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()));
    is_decimal.then(|| word.to_string())
}

fn two_digits(word: &str) -> Option<String> {
    match word.as_bytes() {
        [major @ b'1'..=b'9', minor @ b'0'..=b'9'] => {
            Some(format!("{}.{}", char::from(*major), char::from(*minor)))
        }
        _ => None,
    }
}

fn tokenize(text: &str) -> (&str, Vec<Token<'_>>) {
    let body = text.trim_start();
    let leading = &text[..text.len() - body.len()];
    let mut tokens = Vec::new();
    let mut rest = body;
    while !rest.is_empty() {
        let word_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let (word, after) = rest.split_at(word_end);
        let next = after.trim_start();
        let gap = &after[..after.len() - next.len()];
        tokens.push(split_punctuation(word, gap));
        rest = next;
    }
    (leading, tokens)
}

fn split_punctuation<'a>(word: &'a str, gap: &'a str) -> Token<'a> {
    let is_punctuation = |c: char| !c.is_alphanumeric();
    let unlead = word.trim_start_matches(is_punctuation);
    let core = unlead.trim_end_matches(is_punctuation);
    Token {
        lead: &word[..word.len() - unlead.len()],
        core,
        trail: &unlead[core.len()..],
        gap,
    }
}

#[cfg(test)]
mod tests {
    use super::normalize_versions;

    fn assert_rewrites(cases: &[(&str, &str)]) {
        for (spoken, written) in cases {
            assert_eq!(normalize_versions(spoken), *written, "input: {spoken:?}");
        }
    }

    #[test]
    fn spoken_model_versions_are_written_as_typed() {
        assert_rewrites(&[
            ("Opus five point five", "Opus 5.5"),
            ("Opus 55", "Opus 5.5"),
            ("GPT six point two", "GPT-6.2"),
            ("Qwen three point five", "Qwen 3.5"),
            ("Sonnet four point five", "Sonnet 4.5"),
            ("version two point zero", "v2.0"),
            ("gpt 6.2", "GPT-6.2"),
            ("Gemini 2 point 5", "Gemini 2.5"),
            ("version one point two point three", "v1.2.3"),
        ]);
    }

    #[test]
    fn versions_inside_sentences_keep_their_surroundings() {
        assert_rewrites(&[
            (
                "I switched to Claude Opus five point five, and it's faster.",
                "I switched to Claude Opus 5.5, and it's faster.",
            ),
            ("Try GPT six point two.", "Try GPT-6.2."),
            ("(Opus 55) works", "(Opus 5.5) works"),
            ("  Qwen three point five  next", "  Qwen 3.5  next"),
            (
                "We shipped version two point zero today",
                "We shipped v2.0 today",
            ),
        ]);
    }

    #[test]
    fn ordinary_numbers_and_prose_stay_untouched() {
        for prose in [
            "55 seconds",
            "five point five kilometers",
            "room 55",
            "Llama 70 billion",
            "version 10 is out",
            "version 2.0 shipped",
            "I used GPT five times today",
            "Opus, five point five",
            "Opus five",
            "Opus 5",
            "Opus 105",
            "Opus 05",
            "Sonnet five point",
            "the opus point five",
            "Opusfive point five",
            "",
            "   ",
        ] {
            assert_eq!(normalize_versions(prose), prose, "input: {prose:?}");
        }
    }

    #[test]
    fn swedish_prose_is_never_rewritten() {
        let swedish = "Jag tog fem komma fem kilometer och rum 55 i version två";
        assert_eq!(normalize_versions(swedish), swedish);
    }
}
