//! A stored memory read back for the person: its STTP text parsed, the
//! bookkeeping dropped, and only what it holds kept.
//!
//! A node has four layers, each a glyph, `⟨`, `⏣0` and an object, then
//! `⟩`: provenance `⊕`, envelope `⦿`, content `◈` and metrics `⍉`. The
//! content is what was remembered, as `name(.confidence): value` fields;
//! provenance carries the memory's links to other things.

/// A value in a memory's layers.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Val {
    /// Words in quotes.
    Text(String),
    /// A bare word or number.
    Word(String),
    List(Vec<Val>),
    Fields(Vec<Field>),
}

/// A named value, with how sure the memory is of it when it says.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Field {
    pub(super) key: String,
    pub(super) sure: Option<f64>,
    pub(super) val: Val,
}

/// A memory's link to something else.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Link {
    /// How it relates, in words, such as "Depends on".
    pub(super) rel: String,
    pub(super) target: String,
}

/// What a stored memory holds, for its card.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Memory {
    /// What it remembers, bookkeeping left out.
    pub(super) holds: Vec<Field>,
    pub(super) links: Vec<Link>,
    /// The stored text, as it is.
    pub(super) raw: String,
}

/// Below this, a field shows as something the memory isn't sure of.
pub(super) const UNSURE: f64 = 0.6;

/// Read a stored memory whose headline is `summary`.
pub(super) fn read(raw: &str, summary: &str) -> Memory {
    let content = layer(raw, '◈');
    let provenance = layer(raw, '⊕');
    let holds = content
        .into_iter()
        .filter_map(|f| kept(f, Some(summary)))
        .collect();
    let links = provenance
        .iter()
        .find(|f| f.key == "semantic_links")
        .map(|f| links(&f.val))
        .unwrap_or_default();
    Memory {
        holds,
        links,
        raw: raw.to_string(),
    }
}

/// A field's name, in words: `evidence_refs` is "Evidence".
pub(super) fn label(key: &str) -> String {
    let words = match key {
        "memory_kind" | "kind" => "Kind",
        "paths" => "Files",
        "symbols" => "In the code",
        "evidence_refs" => "Evidence",
        other => other.strip_suffix("_refs").unwrap_or(other),
    };
    sentence(&words.replace(['_', '-'], " "))
}

/// A single value in words; lists and fields are laid out by the card.
pub(super) fn words(v: &Val) -> Option<String> {
    match v {
        Val::Text(t) => Some(t.clone()),
        Val::Word(w) => Some(match w.as_str() {
            "true" => "Yes".into(),
            "false" => "No".into(),
            w if w.parse::<f64>().is_ok() => w.into(),
            w => w.replace('_', " "),
        }),
        Val::List(_) | Val::Fields(_) => None,
    }
}

fn sentence(s: &str) -> String {
    let mut c = s.trim().chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// Whether a field is the store's bookkeeping rather than what was
/// remembered.
fn bookkeeping(key: &str) -> bool {
    key.starts_with('_')
        || key.starts_with("author_")
        || key.ends_with("_id")
        || key.ends_with("_key")
        || key.ends_with("_hash")
        || key.ends_with("_generation")
        || matches!(
            key,
            "id" | "hash"
                | "observed_head"
                | "schema_version"
                | "tier"
                | "retrieval_budget"
                | "timestamp"
                | "rho"
                | "kappa"
                | "psi"
                | "confidence"
        )
}

/// What of a field to show: none of the bookkeeping, nothing empty, and not
/// the summary the card already leads with.
fn kept(f: Field, summary: Option<&str>) -> Option<Field> {
    if bookkeeping(&f.key) {
        return None;
    }
    if let (Some(summary), "summary" | "context_summary", Val::Text(t)) =
        (summary, f.key.as_str(), &f.val)
    {
        let t = t.trim();
        if t.is_empty() || summary.trim().ends_with(t) {
            return None;
        }
    }
    let val = match f.val {
        Val::Fields(fs) => Val::Fields(fs.into_iter().filter_map(|f| kept(f, None)).collect()),
        Val::List(vs) => Val::List(vs.into_iter().filter(|v| !empty(v)).collect()),
        v => v,
    };
    (!empty(&val)).then_some(Field { val, ..f })
}

fn empty(v: &Val) -> bool {
    match v {
        Val::Text(t) => t.trim().is_empty(),
        Val::Word(w) => w.is_empty() || w == "null",
        Val::List(vs) => vs.iter().all(empty),
        Val::Fields(fs) => fs.is_empty(),
    }
}

fn links(v: &Val) -> Vec<Link> {
    let Val::List(items) = v else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let Val::Fields(fs) = item else {
                return None;
            };
            let get = |k: &str| fs.iter().find(|f| f.key == k).and_then(|f| words(&f.val));
            let target = get("target")?;
            let rel = get("rel").unwrap_or_else(|| "related to".into());
            Some(Link {
                rel: sentence(&rel.replace(['_', '-'], " ")),
                target,
            })
        })
        .collect()
}

// ---------------------------------------------------------------- parsing

/// The fields of the layer marked `glyph`, or none when it isn't there or
/// can't be read.
fn layer(raw: &str, glyph: char) -> Vec<Field> {
    let mut p = Parser { s: raw, at: 0 };
    while let Some(c) = p.peek() {
        match c {
            '"' => {
                p.text();
            }
            c if c == glyph => {
                p.bump();
                p.space();
                if p.eat('⟨') {
                    p.space();
                    if p.eat('⏣') {
                        while p.peek().is_some_and(|c| c.is_ascii_digit()) {
                            p.bump();
                        }
                    }
                    p.space();
                    if let Some(Val::Fields(fs)) = p.value() {
                        return fs;
                    }
                    return Vec::new();
                }
            }
            _ => p.bump(),
        }
    }
    Vec::new()
}

struct Parser<'a> {
    s: &'a str,
    at: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.s[self.at..].chars().next()
    }
    fn bump(&mut self) {
        if let Some(c) = self.peek() {
            self.at += c.len_utf8();
        }
    }
    fn eat(&mut self, c: char) -> bool {
        let hit = self.peek() == Some(c);
        if hit {
            self.bump();
        }
        hit
    }
    fn space(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.bump();
        }
    }
    fn value(&mut self) -> Option<Val> {
        self.space();
        match self.peek()? {
            '{' => {
                self.bump();
                let mut fields = Vec::new();
                loop {
                    self.space();
                    match self.peek()? {
                        '}' => {
                            self.bump();
                            return Some(Val::Fields(fields));
                        }
                        ',' => self.bump(),
                        _ => fields.push(self.field()?),
                    }
                }
            }
            '[' => {
                self.bump();
                let mut items = Vec::new();
                loop {
                    self.space();
                    match self.peek()? {
                        ']' => {
                            self.bump();
                            return Some(Val::List(items));
                        }
                        ',' => self.bump(),
                        _ => items.push(self.value()?),
                    }
                }
            }
            '"' => Some(Val::Text(self.text())),
            _ => {
                let from = self.at;
                while self
                    .peek()
                    .is_some_and(|c| !matches!(c, ',' | '}' | ']' | '\n' | '⟩'))
                {
                    self.bump();
                }
                let word = self.s[from..self.at].trim();
                (!word.is_empty()).then(|| Val::Word(word.to_string()))
            }
        }
    }
    /// `name(.95): value`, the name bare or in quotes.
    fn field(&mut self) -> Option<Field> {
        let key = if self.peek() == Some('"') {
            self.text()
        } else {
            let from = self.at;
            while self
                .peek()
                .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
            {
                self.bump();
            }
            self.s[from..self.at].to_string()
        };
        if key.is_empty() {
            return None;
        }
        self.space();
        let mut sure = None;
        if self.eat('(') {
            let from = self.at;
            while self.peek().is_some_and(|c| c != ')') {
                self.bump();
            }
            sure = self.s[from..self.at].trim().parse().ok();
            self.eat(')');
            self.space();
        }
        if !self.eat(':') {
            return None;
        }
        let val = self.value()?;
        Some(Field { key, sure, val })
    }
    /// A quoted string from here, its escapes read as JSON's.
    fn text(&mut self) -> String {
        let from = self.at;
        self.bump();
        let mut escaped = false;
        while let Some(c) = self.peek() {
            self.bump();
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => break,
                _ => {}
            }
        }
        let quoted = &self.s[from..self.at];
        serde_json::from_str(quoted).unwrap_or_else(|_| quoted.trim_matches('"').to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODER: &str = r#"⊕⟨ ⏣0{ trigger: manual, response_format: temporal_node, origin_session: "s-1", compression_depth: 1, parent_node: null, semantic_links: [{ rel: "depends_on", target: "node:abc", confidence: 0.900 }], prime: { attractor_config: { stability: 0.94, friction: 0.16, logic: 0.99, autonomy: 0.84 }, context_summary: "decision: Keep the parser strict", relevant_tier: raw, retrieval_budget: 12, semantic_tags: ["a"] } } ⟩
⦿⟨ ⏣0{ timestamp: "2026-12-01T10:00:00.000Z", tier: raw, session_id: "s-1", schema_version: "sttp-1.0", user_avec: { stability: 0.90, friction: 0.20, logic: 0.96, autonomy: 0.84, psi: 2.90 }, model_avec: { stability: 0.94, friction: 0.16, logic: 0.99, autonomy: 0.84, psi: 2.93 } } ⟩
◈⟨ ⏣0{
    memory_kind(.99): "decision",
    summary(.98): "Keep the parser strict",
    observed_head(.99): "4b0ad6d",
    dedupe_key(.99): "k",
    repo_id(.99): "r",
    work_id(.99): "w",
    branch(.99): "main",
    environment_id(.99): "d:g1",
    environment_generation(.99): 1,
    author_agent(.99): "coder",
    author_session(.99): "s-1",
    author_turn(.99): "t",
    author_attempt(.99): "a",
    details(.95): "Braces { in text } stay text, and \"quotes\" too",
    paths(.98): ["src/parser.rs", "src/lexer.rs"],
    symbols(.55): ["Parser::value"]
} ⟩
⍉⟨ ⏣0{ rho: 0.98, kappa: 0.99, psi: 2.93, compression_avec: { stability: 0.94, friction: 0.16, logic: 0.99, autonomy: 0.84, psi: 2.93 } } ⟩"#;

    #[test]
    fn a_coder_memory_keeps_what_it_remembers() {
        let m = read(CODER, "decision: Keep the parser strict");
        let keys: Vec<&str> = m.holds.iter().map(|f| f.key.as_str()).collect();
        assert_eq!(
            keys,
            ["memory_kind", "branch", "details", "paths", "symbols"]
        );
        let details = &m.holds[2];
        assert_eq!(
            details.val,
            Val::Text("Braces { in text } stay text, and \"quotes\" too".into())
        );
        assert_eq!(details.sure, Some(0.95));
        assert_eq!(
            m.holds[3].val,
            Val::List(vec![
                Val::Text("src/parser.rs".into()),
                Val::Text("src/lexer.rs".into())
            ])
        );
        assert!(m.holds[4].sure.unwrap() < UNSURE, "the unsure one says so");
        assert_eq!(
            m.links,
            [Link {
                rel: "Depends on".into(),
                target: "node:abc".into()
            }]
        );
        assert_eq!(m.raw, CODER);
    }

    #[test]
    fn nested_fields_and_bare_words_read_as_words() {
        let raw = "◈⟨ ⏣0{ focus(.99): \"grammar update\", decision(.96): { parser_mode(.95): strict_and_tolerant, _internal: 1, ready: true }, empty(.9): \"\", none: null } ⟩";
        let m = read(raw, "");
        assert_eq!(m.holds.len(), 2);
        assert_eq!(label(&m.holds[1].key), "Decision");
        let Val::Fields(inner) = &m.holds[1].val else {
            panic!("fields")
        };
        let shown: Vec<_> = inner
            .iter()
            .map(|f| (label(&f.key), words(&f.val).unwrap()))
            .collect();
        assert_eq!(
            shown,
            [
                ("Parser mode".to_string(), "strict and tolerant".to_string()),
                ("Ready".to_string(), "Yes".to_string())
            ]
        );
    }

    #[test]
    fn labels_read_as_words() {
        assert_eq!(label("evidence_refs"), "Evidence");
        assert_eq!(label("memory_kind"), "Kind");
        assert_eq!(label("source_refs"), "Source");
        assert_eq!(label("next-step"), "Next step");
    }

    #[test]
    fn what_cannot_be_read_holds_nothing() {
        for raw in ["", "not a memory", "◈⟨ ⏣0{ broken: ", "◈⟨ ⏣0{ a b c } ⟩"] {
            let m = read(raw, "x");
            assert!(m.holds.is_empty(), "{raw:?}");
            assert!(m.links.is_empty());
        }
    }
}
