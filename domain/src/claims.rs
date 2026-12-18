//! What a model reads out of a document, and what code accepts of it. A claim is kept only if
//! its quote occurs in the text the model read, its figure occurs in the quote, and every id
//! it uses was offered. Proposed topics and metrics are matched to existing ones by name.

use std::collections::HashSet;

use chrono::NaiveDate;
use serde::Deserialize;

use crate::filing_profile::normalize;

pub const RULE_VERSION: &str = "claims/5";
/// Claims kept from one reading: 25, or one per 2,500 characters read for long filings, at most 100.
pub const MIN_CLAIMS: usize = 25;
pub const MAX_CLAIMS: usize = 100;
const CHARS_PER_CLAIM: usize = 2_500;

pub fn max_claims(passage_chars: usize) -> usize {
    (passage_chars / CHARS_PER_CLAIM).clamp(MIN_CLAIMS, MAX_CLAIMS)
}
/// A proposal becomes a label once claims from this many sources use it.
pub const MIN_SOURCES: i64 = 2;
/// `subject_id` for a claim about something other than the company or an offered entity.
pub const OTHER_SUBJECT: i64 = -1;
/// `subject_id` for the company itself.
pub const COMPANY_SUBJECT: i64 = 0;
/// `metric_id` when the model proposes a new metric.
pub const NEW_METRIC: i64 = -1;
const MIN_QUOTE_CHARS: usize = 15;
/// A table cell ("Ireland17%") is enough when the figure in it is checked.
const MIN_FIGURE_QUOTE_CHARS: usize = 5;
const MAX_QUOTE_CHARS: usize = 800;
const MAX_STATEMENT_CHARS: usize = 400;
const MAX_FIELD_CHARS: usize = 120;
const MAX_LABEL_CHARS: usize = 60;
const MAX_LABEL_WORDS: usize = 6;
/// Metrics need room: "Commercial backlog expected to be recognized within 12 months".
const MAX_METRIC_CHARS: usize = 100;
const MAX_METRIC_WORDS: usize = 12;

#[derive(Debug, Clone, Deserialize)]
pub struct RawReading {
    pub summary: String,
    pub relevance: RawRelevance,
    pub claims: Vec<RawClaim>,
}

/// What the article itself is worth, 0 to 100, judged from the text the model read.
#[derive(Debug, Clone, Deserialize)]
pub struct RawRelevance {
    pub questions: Vec<RawQuestionRelevance>,
    pub general: i64,
    pub general_reason: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawQuestionRelevance {
    pub question_id: i64,
    pub relevance: i64,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Relevance {
    /// Every offered question once: (id, score, reason); 0 and an empty reason if not rated.
    pub questions: Vec<(i64, u8, String)>,
    pub general: u8,
    pub general_reason: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawClaim {
    pub statement: String,
    pub quote: String,
    pub claim_type: String,
    pub subject_id: i64,
    pub subject_name: String,
    pub attributed_to: String,
    pub stated_on: Option<String>,
    pub figure: Option<RawFigure>,
    pub topic_ids: Vec<i64>,
    pub new_topic: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawFigure {
    pub metric_id: i64,
    pub new_metric: String,
    pub unit: String,
    pub value: f64,
    pub scale: String,
    pub period: String,
    pub basis: String,
}

macro_rules! str_enum {
    ($name:ident { $($v:ident = $s:literal),* $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($v),* }
        impl $name {
            pub const ALL: &[$name] = &[$($name::$v),*];
            pub fn as_str(self) -> &'static str {
                match self { $($name::$v => $s),* }
            }
            pub fn parse(s: &str) -> Option<$name> {
                match s { $($s => Some($name::$v),)* _ => None }
            }
        }
    };
}

str_enum!(ClaimType {
    Result = "result",
    Guidance = "guidance",
    Event = "event",
    Plan = "plan",
    Assessment = "assessment",
    Opinion = "opinion",
    Rumor = "rumor",
});

str_enum!(Scale {
    One = "one",
    Thousand = "thousand",
    Million = "million",
    Billion = "billion",
    Trillion = "trillion",
});

impl Scale {
    /// Ways a text says the scale next to a number (English, German, French, Spanish).
    fn markers(self) -> &'static [&'static str] {
        match self {
            Scale::One => &[],
            Scale::Thousand => &["thousand", "k", "000", "tausend", "mille", "mil"],
            Scale::Million => &["million", "mn", "mln", "m", "mio", "millionen", "millones"],
            Scale::Billion => &[
                "billion",
                "bn",
                "bln",
                "b",
                "mrd",
                "milliard",
                "milliarden",
                "billones",
                "mil millones",
            ],
            Scale::Trillion => &["trillion", "tn", "t", "billionen", "trillones"],
        }
    }
}

/// A label the model chose or proposed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LabelRef {
    Existing(i64),
    New(String),
}

#[derive(Debug, Clone)]
pub struct Label {
    pub id: i64,
    pub name: String,
    pub aliases: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Figure {
    pub metric: LabelRef,
    pub unit: String,
    pub value: f64,
    pub scale: Scale,
    pub period: String,
    pub basis: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Claim {
    pub statement: String,
    pub quote: String,
    pub claim_type: ClaimType,
    /// None for the company itself or something not offered.
    pub subject_entity: Option<i64>,
    pub subject_name: String,
    pub attributed_to: String,
    /// When it was said or the figure given, if the document tells.
    pub stated_on: Option<NaiveDate>,
    pub figure: Option<Figure>,
    pub topics: Vec<LabelRef>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Checked {
    pub claim: Claim,
    pub rejection: Option<&'static str>,
}

pub struct Offered<'a> {
    pub company: &'a str,
    pub entities: &'a HashSet<i64>,
    pub questions: &'a HashSet<i64>,
    pub topics: &'a [Label],
    pub metrics: &'a [Label],
    /// Nothing can have been said later than this.
    pub read_on: NaiveDate,
    /// Claims past this many are dropped; see `max_claims`.
    pub max_claims: usize,
}

#[derive(Debug, Default)]
pub struct Verified {
    pub summary: String,
    pub relevance: Relevance,
    pub claims: Vec<Checked>,
    /// Claims whose type or scale is not one of ours; a strict schema prevents these.
    pub malformed: usize,
    /// Claims past the reading's cap.
    pub dropped: usize,
    /// Figures left off before checking the claim, e.g. for an unusable metric name.
    pub figures_dropped: usize,
}

/// `text` is exactly what the model read.
pub fn verify(raw: &RawReading, text: &str, offered: &Offered<'_>) -> Verified {
    let haystack = squash(text);
    let mut out = Verified {
        summary: clip(&raw.summary, MAX_STATEMENT_CHARS),
        relevance: relevance(&raw.relevance, offered),
        dropped: raw.claims.len().saturating_sub(offered.max_claims),
        ..Verified::default()
    };
    let mut seen: HashSet<String> = HashSet::new();
    for item in raw.claims.iter().take(offered.max_claims) {
        let Some((claim, figure_dropped)) = build(item, offered) else {
            out.malformed += 1;
            continue;
        };
        let rejection = check(item, &claim, &haystack, offered).err().or_else(|| {
            (!seen.insert(claim.quote.to_lowercase() + "|" + &claim.statement))
                .then_some("duplicate")
        });
        out.figures_dropped += usize::from(figure_dropped);
        out.claims.push(Checked { claim, rejection });
    }
    out
}

fn relevance(raw: &RawRelevance, offered: &Offered<'_>) -> Relevance {
    let score = |v: i64| v.clamp(0, 100) as u8;
    let mut ids: Vec<i64> = offered.questions.iter().copied().collect();
    ids.sort_unstable();
    Relevance {
        questions: ids
            .into_iter()
            .map(
                |q| match raw.questions.iter().find(|r| r.question_id == q) {
                    Some(r) => (q, score(r.relevance), clip(&r.reason, MAX_STATEMENT_CHARS)),
                    None => (q, 0, String::new()),
                },
            )
            .collect(),
        general: score(raw.general),
        general_reason: clip(&raw.general_reason, MAX_STATEMENT_CHARS),
    }
}

/// The claim, and whether its figure was left off.
fn build(item: &RawClaim, offered: &Offered<'_>) -> Option<(Claim, bool)> {
    let quote = normalize(&item.quote);
    let figure = item
        .figure
        .as_ref()
        .and_then(|f| figure(f, &quote, offered));
    let figure_dropped = item.figure.is_some() && figure.is_none();
    let mut topics: Vec<LabelRef> = Vec::new();
    let mut push = |t: LabelRef| {
        if !topics.contains(&t) {
            topics.push(t);
        }
    };
    let known: HashSet<i64> = offered.topics.iter().map(|t| t.id).collect();
    for id in &item.topic_ids {
        if known.contains(id) {
            push(LabelRef::Existing(*id));
        }
    }
    if let Some(name) = label_name(&item.new_topic, MAX_LABEL_WORDS, MAX_LABEL_CHARS) {
        push(match_label(&name, offered.topics).map_or(LabelRef::New(name), LabelRef::Existing));
    }
    let subject_entity = (item.subject_id > 0).then_some(item.subject_id);
    let subject_name = match item.subject_id {
        COMPANY_SUBJECT => offered.company.to_string(),
        _ => clip(&item.subject_name, MAX_FIELD_CHARS),
    };
    Some((
        Claim {
            statement: clip(&item.statement, MAX_STATEMENT_CHARS * 2),
            quote,
            claim_type: ClaimType::parse(&item.claim_type)?,
            subject_entity,
            subject_name,
            attributed_to: clip(&item.attributed_to, MAX_FIELD_CHARS),
            stated_on: item
                .stated_on
                .as_deref()
                .and_then(|d| d.parse().ok())
                .filter(|d| *d <= offered.read_on),
            figure,
            topics,
        },
        figure_dropped,
    ))
}

fn figure(f: &RawFigure, quote: &str, offered: &Offered<'_>) -> Option<Figure> {
    let metric = if f.metric_id == NEW_METRIC {
        let name = label_name(&f.new_metric, MAX_METRIC_WORDS, MAX_METRIC_CHARS)?;
        match_label(&name, offered.metrics).map_or(LabelRef::New(name), LabelRef::Existing)
    } else {
        LabelRef::Existing(f.metric_id)
    };
    let name = match &metric {
        LabelRef::New(name) => Some(name.as_str()),
        LabelRef::Existing(id) => offered
            .metrics
            .iter()
            .find(|m| m.id == *id)
            .map(|m| m.name.as_str()),
    };
    // "Fell 11%" under a growth metric is -11, whichever way the model wrote it.
    let value = if f.value > 0.0 && name.is_some_and(measures_change) && declines(quote, f.value) {
        -f.value
    } else {
        f.value
    };
    Some(Figure {
        metric,
        unit: clip(&f.unit, MAX_FIELD_CHARS),
        value,
        scale: Scale::parse(&f.scale)?,
        period: clip(&f.period, MAX_FIELD_CHARS),
        basis: clip(&f.basis, MAX_FIELD_CHARS),
    })
}

fn check(
    item: &RawClaim,
    claim: &Claim,
    haystack: &str,
    offered: &Offered<'_>,
) -> Result<(), &'static str> {
    if claim.statement.is_empty() {
        return Err("statement empty");
    }
    if claim.statement.chars().count() > MAX_STATEMENT_CHARS {
        return Err("statement too long");
    }
    if claim.attributed_to.is_empty() {
        return Err("no attribution");
    }
    let len = claim.quote.chars().count();
    let min = if claim.figure.is_some() {
        MIN_FIGURE_QUOTE_CHARS
    } else {
        MIN_QUOTE_CHARS
    };
    if len < min {
        return Err("quote too short");
    }
    if len > MAX_QUOTE_CHARS {
        return Err("quote too long");
    }
    let quote = squash(&claim.quote);
    if quote.is_empty() || quote.contains("[…]") || !haystack.contains(&quote) {
        return Err("quote not in document");
    }
    match item.subject_id {
        COMPANY_SUBJECT => {}
        OTHER_SUBJECT if !claim.subject_name.is_empty() => {}
        OTHER_SUBJECT => return Err("subject unnamed"),
        id if offered.entities.contains(&id) => {}
        _ => return Err("subject not offered"),
    }
    if let Some(f) = &claim.figure {
        if let LabelRef::Existing(id) = f.metric
            && !offered.metrics.iter().any(|m| m.id == id)
        {
            return Err("metric not offered");
        }
        if !f.value.is_finite() {
            return Err("value not a number");
        }
        if !states(&claim.quote, f.value) {
            return Err("value not in quote");
        }
        if !has_scale(&claim.quote, f.scale, f.value) && !table_scale(haystack, &quote, f.scale) {
            return Err("scale not in quote");
        }
    }
    Ok(())
}

/// Whether the quote states this value. A negative one may be written as a decline ("decreased
/// 3%") or in an accountant's parentheses ("(1,288)").
pub fn states(quote: &str, value: f64) -> bool {
    let quoted = numbers(quote);
    quoted.iter().any(|n| same(*n, value))
        || (value < 0.0
            && quoted.iter().any(|n| same(*n, -value))
            && (declines(quote, -value) || in_parentheses(quote, -value)))
}

fn in_parentheses(quote: &str, value: f64) -> bool {
    quote.split('(').skip(1).any(|s| {
        s.split_once(')').is_some_and(|(inner, _)| {
            inner
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '$' | ' ' | '%'))
                && numbers(inner).iter().any(|n| same(*n, value))
        })
    })
}

/// A metric whose sign says which way something moved.
fn measures_change(metric: &str) -> bool {
    metric
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| matches!(w, "growth" | "change" | "increase"))
}

const DOWN: &[&str] = &[
    "down",
    "decrease",
    "decreased",
    "decreases",
    "decline",
    "declined",
    "declines",
    "fell",
    "fall",
    "falls",
    "fallen",
    "drop",
    "dropped",
    "drops",
    "lower",
    "shrank",
    "lost",
];
const UP: &[&str] = &[
    "up",
    "increase",
    "increased",
    "increases",
    "grew",
    "grow",
    "grows",
    "growth",
    "grown",
    "rose",
    "rise",
    "rises",
    "risen",
    "gain",
    "gained",
    "gains",
    "higher",
    "climbed",
    "jumped",
];
/// "Fell to 39%" gives a level, not a change.
const LEVEL: &[&str] = &["to", "from", "at"];

/// Whether the text says something moved down by `value`: the nearest direction word before
/// the number in its clause, or else just after it, is one of decline.
fn declines(text: &str, value: f64) -> bool {
    let words: Vec<&str> = text.split_whitespace().collect();
    let bare = |w: &str| {
        w.trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase()
    };
    let ends = |w: &str| w.ends_with(['.', ';', ',', ':']);
    let direction = |w: &str| {
        let w = bare(w);
        if DOWN.contains(&w.as_str()) {
            Some(true)
        } else {
            UP.contains(&w.as_str()).then_some(false)
        }
    };
    words.iter().enumerate().any(|(i, w)| {
        if !numbers(w).iter().any(|n| same(*n, value))
            || (i > 0 && LEVEL.contains(&bare(words[i - 1]).as_str()))
        {
            return false;
        }
        let before = words[..i]
            .iter()
            .rev()
            .take_while(|w| !ends(w))
            .find_map(|w| direction(w));
        let after = || {
            (!ends(w))
                .then(|| words[i + 1..].iter().take(2).find_map(|w| direction(w)))
                .flatten()
        };
        before.or_else(after).unwrap_or(false)
    })
}

/// Whether a table caption gives the scale the quoted cell leaves out: the last one before the
/// quote ("(In millions, except per share amounts)"), in the same part of the document. Both
/// texts are squashed. A quote that names another scale itself is taken at its word.
fn table_scale(haystack: &str, quote: &str, scale: Scale) -> bool {
    const CAPTIONS: &[(&str, Scale)] = &[
        ("inthousands", Scale::Thousand),
        ("inmillions", Scale::Million),
        ("inbillions", Scale::Billion),
    ];
    if ["thousand", "million", "billion", "trillion"]
        .iter()
        .any(|s| quote.contains(s))
    {
        return false;
    }
    haystack.match_indices(quote).any(|(at, _)| {
        let before = &haystack[..at];
        let before = before.rfind("[…]").map_or(before, |cut| &before[cut..]);
        CAPTIONS
            .iter()
            .flat_map(|(caption, s)| {
                before
                    .match_indices(caption)
                    .filter(|(i, c)| before[i + c.len()..].starts_with([')', ',']))
                    .map(move |(i, _)| (i, *s))
            })
            .max_by_key(|(i, _)| *i)
            .is_some_and(|(_, s)| s == scale)
    })
}

fn same(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9_f64.max(b.abs() * 1e-6)
}

/// For finding a quote: case, whitespace and invisible characters vary between the page
/// text and what a model copies ("provider).Update", zero-width joiners inside words).
fn squash(s: &str) -> String {
    normalize(s)
        .chars()
        .filter(|c| {
            !c.is_whitespace()
                && !matches!(c, '\u{00AD}' | '\u{200B}'..='\u{200F}' | '\u{2060}'..='\u{2064}' | '\u{FEFF}')
        })
        .flat_map(char::to_lowercase)
        .collect()
}

fn clip(s: &str, max: usize) -> String {
    let s = normalize(s);
    s.chars().take(max).collect()
}

fn label_name(s: &str, max_words: usize, max_chars: usize) -> Option<String> {
    let s = normalize(s)
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_string();
    let ok = !s.is_empty() && s.chars().count() <= max_chars && s.split(' ').count() <= max_words;
    ok.then_some(s)
}

/// Words that decide whether two label names are the same label.
pub fn label_key(name: &str) -> String {
    const SKIP: &[&str] = &["and", "of", "the", "for", "in", "on", "a", "an", "to", "s"];
    name.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !SKIP.contains(w))
        .map(|w| {
            if w.len() > 3 && w.ends_with('s') && !w.ends_with("ss") {
                &w[..w.len() - 1]
            } else {
                w
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn match_label(name: &str, labels: &[Label]) -> Option<i64> {
    let key = label_key(name);
    labels
        .iter()
        .find(|l| {
            std::iter::once(&l.name)
                .chain(&l.aliases)
                .any(|n| label_key(n) == key)
        })
        .map(|l| l.id)
}

/// Every number written in digits, read both ways where "1.234" or "1,5" is ambiguous.
pub fn numbers(text: &str) -> Vec<f64> {
    let mut out = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len()
            && (chars[i].is_ascii_digit()
                || (matches!(chars[i], ',' | '.' | '\'')
                    && chars.get(i + 1).is_some_and(char::is_ascii_digit)))
        {
            i += 1;
        }
        let token: String = chars[start..i].iter().collect();
        let negative = start > 0 && matches!(chars[start - 1], '-' | '−');
        for v in readings(&token) {
            if negative {
                out.push(-v);
            }
            out.push(v);
        }
    }
    out
}

fn readings(token: &str) -> Vec<f64> {
    let parse = |s: String| s.parse::<f64>().ok();
    let groups_of_three = |sep: char| token.split(sep).skip(1).all(|g| g.len() == 3);
    let token = token.replace('\'', "");
    let (dots, commas) = (token.matches('.').count(), token.matches(',').count());
    let mut out = Vec::new();
    match (dots, commas) {
        (0, 0) => out.extend(parse(token.clone())),
        (_, 0) => {
            if dots == 1 {
                out.extend(parse(token.clone()));
            }
            if groups_of_three('.') {
                out.extend(parse(token.replace('.', "")));
            }
        }
        (0, _) => {
            if groups_of_three(',') {
                out.extend(parse(token.replace(',', "")));
            }
            if commas == 1 {
                out.extend(parse(token.replace(',', ".")));
            }
        }
        _ => {
            let last_dot = token.rfind('.');
            let last_comma = token.rfind(',');
            if last_dot > last_comma {
                out.extend(parse(token.replace(',', "")));
            } else {
                out.extend(parse(token.replace('.', "").replace(',', ".")));
            }
        }
    }
    out
}

/// Whether the quote writes the scale (`thousand`, `million`…) next to its figures; an unknown
/// scale counts as written.
pub fn scale_written(quote: &str, scale: &str, value: f64) -> bool {
    Scale::parse(scale).is_none_or(|s| has_scale(quote, s, value))
}

/// Whether the quote writes this scale next to its figures.
fn has_scale(quote: &str, scale: Scale, value: f64) -> bool {
    if scale == Scale::One {
        return true;
    }
    let lower = quote.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let glued = |m: &str| {
        words.iter().any(|w| {
            w.strip_suffix(m)
                .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        })
    };
    scale.markers().iter().any(|m| {
        if m.contains(' ') {
            lower.contains(m)
        } else if *m == "000" {
            // "51,000" is 51 thousand, not 51,000 thousand.
            value.abs() < 1000.0 && (lower.contains(",000") || lower.contains(".000"))
        } else {
            words.contains(m) || glued(m)
        }
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn long_filings_may_give_more_claims() {
        assert_eq!(super::max_claims(8_000), 25);
        assert_eq!(super::max_claims(132_843), 53);
        assert_eq!(super::max_claims(400_000), 100);
    }

    use super::*;

    const TEXT: &str = "Microsoft said Azure revenue grew 39% in the quarter.\n\
        Intelligent Cloud revenue was $29.9 billion, up 21%.\n\
        Der Umsatz stieg auf 65,6 Mrd. Dollar.\n";

    fn offered<'a>(
        e: &'a HashSet<i64>,
        q: &'a HashSet<i64>,
        t: &'a [Label],
        m: &'a [Label],
    ) -> Offered<'a> {
        Offered {
            company: "Microsoft",
            entities: e,
            questions: q,
            topics: t,
            metrics: m,
            read_on: NaiveDate::MAX,
            max_claims: MIN_CLAIMS,
        }
    }

    fn raw(quote: &str, figure: Option<RawFigure>) -> RawClaim {
        RawClaim {
            statement: "Azure grew.".into(),
            quote: quote.into(),
            claim_type: "result".into(),
            subject_id: 7,
            subject_name: "Azure".into(),
            attributed_to: "Microsoft".into(),
            stated_on: None,
            figure,
            topic_ids: vec![1, 99],
            new_topic: "".into(),
        }
    }

    fn fig(value: f64, scale: &str) -> RawFigure {
        RawFigure {
            metric_id: NEW_METRIC,
            new_metric: "Azure revenue growth".into(),
            unit: "%".into(),
            value,
            scale: scale.into(),
            period: "quarter".into(),
            basis: "".into(),
        }
    }

    fn run(claims: Vec<RawClaim>) -> Verified {
        let e = HashSet::from([7]);
        let q = HashSet::from([2]);
        let t = [Label {
            id: 1,
            name: "Cloud growth".into(),
            aliases: vec![],
        }];
        let m = [Label {
            id: 5,
            name: "Azure Revenue Growths".into(),
            aliases: vec![],
        }];
        verify(
            &RawReading {
                summary: "s".into(),
                relevance: RawRelevance {
                    questions: vec![RawQuestionRelevance {
                        question_id: 2,
                        relevance: 140,
                        reason: "r".into(),
                    }],
                    general: 30,
                    general_reason: "g".into(),
                },
                claims,
            },
            TEXT,
            &offered(&e, &q, &t, &m),
        )
    }

    fn rejections(v: &Verified) -> Vec<Option<&'static str>> {
        v.claims.iter().map(|c| c.rejection).collect()
    }

    #[test]
    fn accepts_quoted_figures_and_matches_proposed_labels() {
        let v = run(vec![raw(
            "Azure revenue grew 39% in the quarter",
            Some(fig(39.0, "one")),
        )]);
        assert_eq!(rejections(&v), vec![None]);
        let c = &v.claims[0].claim;
        assert_eq!(c.subject_entity, Some(7));
        assert_eq!(c.figure.as_ref().unwrap().metric, LabelRef::Existing(5));
        assert_eq!(c.topics, vec![LabelRef::Existing(1)]);
        assert_eq!(v.relevance.questions, vec![(2, 100, "r".to_string())]);
        assert_eq!(v.relevance.general, 30);
    }

    #[test]
    fn rejects_what_the_text_does_not_say() {
        let v = run(vec![
            raw("Azure revenue grew 40% in the quarter", None),
            raw(
                "Azure revenue grew 39% in the quarter",
                Some(fig(40.0, "one")),
            ),
            raw(
                "Intelligent Cloud revenue was $29.9 billion",
                Some(fig(29.9, "million")),
            ),
            raw("short", None),
        ]);
        assert_eq!(
            rejections(&v),
            vec![
                Some("quote not in document"),
                Some("value not in quote"),
                Some("scale not in quote"),
                Some("quote too short")
            ]
        );
    }

    #[test]
    fn reads_european_numbers_and_scales() {
        let v = run(vec![raw(
            "Der Umsatz stieg auf 65,6 Mrd. Dollar",
            Some(fig(65.6, "billion")),
        )]);
        assert_eq!(rejections(&v), vec![None]);
        assert!(numbers("1,234.5 and 1.234,5 and 7'000").contains(&1234.5));
        assert!(numbers("7'000").contains(&7000.0));
        assert!(numbers("$29.9bn").contains(&29.9));
        assert!(has_scale("Nearly 51,000 passengers", Scale::Thousand, 51.0));
        assert!(!has_scale(
            "Nearly 51,000 passengers",
            Scale::Thousand,
            51_000.0
        ));
        assert!(
            has_scale("$29.9bn", Scale::Billion, 1.0) && !has_scale("$29.9bn", Scale::Million, 1.0)
        );
        assert!(numbers("Ireland17%").contains(&17.0));
    }

    #[test]
    fn declines_are_negative_under_a_change_metric() {
        let q = "Revenue in More Personal Computing was $14.3 billion and decreased 3%";
        assert!(states(q, -3.0) && !states(q, -14.3));
        assert!(states(
            "devices revenue decreased $1.0 billion or 22%",
            -22.0
        ));
        assert!(states(
            "Shares are down an average of 44% from their peaks",
            -44.0
        ));
        assert!(states("a 5% decline in units", -5.0));
        assert!(!states("Azure revenue grew 39%", -39.0));
        assert!(!states("Azure growth fell to 39%", -39.0));
        assert!(!states("Xbox fell 5%, while Azure grew 39%", -39.0));
        assert!(!states("Azure, up 39%, offset lower Windows sales", -39.0));
        assert!(states("Accounts payable (1,288) 958", -1288.0));
        assert!(!states("Accounts payable (1,288) 958", -958.0));

        let text = "Azure revenue fell 11% in the quarter.";
        let (e, questions) = (HashSet::from([7]), HashSet::new());
        let value = |metric: &str, v: f64| {
            let mut f = fig(v, "one");
            f.new_metric = metric.into();
            let item = raw("Azure revenue fell 11%", Some(f));
            let reading = RawReading {
                summary: String::new(),
                relevance: RawRelevance {
                    questions: vec![],
                    general: 0,
                    general_reason: String::new(),
                },
                claims: vec![item],
            };
            let v = verify(&reading, text, &offered(&e, &questions, &[], &[]));
            assert_eq!(v.claims[0].rejection, None);
            v.claims[0].claim.figure.as_ref().unwrap().value
        };
        assert_eq!(value("Azure revenue growth", 11.0), -11.0);
        assert_eq!(value("Azure revenue growth", -11.0), -11.0);
        assert_eq!(value("Azure revenue shortfall", 11.0), 11.0);
    }

    #[test]
    fn a_table_caption_gives_the_scale_of_its_cells() {
        let text = squash(
            "(In thousands)\nUnits 900\n(In millions, except per share amounts) (Unaudited)\n\
             Revenue $ 331,839\nNet cash from operations 35,758 22,291\nIn millions of homes 77\n\
             Growth was $29.9 billion\n[…]\nEmployees 228,000\n",
        );
        let scale = |quote: &str, s| table_scale(&text, &squash(quote), s);
        assert!(scale("Revenue $ 331,839", Scale::Million));
        assert!(scale(
            "Net cash from operations 35,758 22,291",
            Scale::Million
        ));
        assert!(!scale("Revenue $ 331,839", Scale::Billion));
        assert!(scale("Units 900", Scale::Thousand) && !scale("Units 900", Scale::Million));
        assert!(!scale("Growth was $29.9 billion", Scale::Million));
        assert!(!scale("Employees 228,000", Scale::Million));
    }

    #[test]
    fn subjects_and_duplicates() {
        let mut other = raw("Azure revenue grew 39% in the quarter", None);
        other.subject_id = OTHER_SUBJECT;
        other.subject_name = String::new();
        let mut unknown = raw("Intelligent Cloud revenue was $29.9 billion", None);
        unknown.subject_id = 42;
        let dup = raw("Azure revenue grew 39% in the quarter", None);
        let v = run(vec![dup.clone(), dup, other, unknown]);
        assert_eq!(
            rejections(&v),
            vec![
                None,
                Some("duplicate"),
                Some("subject unnamed"),
                Some("subject not offered")
            ]
        );
    }

    #[test]
    fn quotes_survive_missing_spaces_invisible_characters_and_table_cells() {
        let text = "the identity provider).Update API Management with the new secret.\n\
            so \u{200C}easy to exploit\n[…]\nIreland17%\n";
        let mut a = raw("the identity provider). Update API Management", None);
        a.subject_id = OTHER_SUBJECT;
        let b = raw("so easy to exploit and", None);
        let mut c = raw("Ireland17%", Some(fig(17.0, "one")));
        c.subject_id = OTHER_SUBJECT;
        let mut long = fig(17.0, "one");
        long.new_metric = "a b c d e f g h i j k l m n".into();
        let d = raw("Ireland17%", Some(long));
        let e = HashSet::from([7]);
        let q = HashSet::new();
        let v = verify(
            &RawReading {
                summary: String::new(),
                relevance: RawRelevance {
                    questions: vec![],
                    general: 0,
                    general_reason: String::new(),
                },
                claims: vec![a, b, c, d, raw("easy to exploit […] Ireland17%", None)],
            },
            text,
            &offered(&e, &q, &[], &[]),
        );
        assert_eq!(
            rejections(&v),
            vec![
                None,
                Some("quote not in document"),
                None,
                Some("quote too short"),
                Some("quote not in document")
            ]
        );
        assert_eq!(v.figures_dropped, 1);
        assert!(v.claims[3].claim.figure.is_none());
    }

    #[test]
    fn label_keys_ignore_case_plurals_and_filler() {
        assert_eq!(label_key("AI Agents and Seats"), label_key("ai agent seat"));
        assert_ne!(label_key("Azure growth"), label_key("Azure margins"));
        assert_eq!(
            label_name("  \"Cloud capex\". ", 6, 60),
            Some("Cloud capex".into())
        );
        assert_eq!(label_name("", 6, 60), None);
    }
}
