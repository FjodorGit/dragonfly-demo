//! Whether a lead is worth following. Code rules decide the clear cases; a model labels the
//! rest from title and snippet, and code turns those labels into the verdict.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

pub const RULE_VERSION: &str = "screen/3";
pub const MAX_REASON_CHARS: usize = 300;

/// The company's own reports, followed without asking: they are what it says about itself.
/// Their press-release exhibits (EX-99) count too.
const OWN_REPORTS: &[&str] = &[
    "10-K", "10-Q", "8-K", "DEF 14A", "20-F", "40-F", "6-K", "10-KT",
];

/// Forms that mention a company without saying anything about it: structured notes,
/// fund holdings, and insider trade forms (structured; read by code, not a model).
const NOISE_FORMS: &[&str] = &[
    "424B2", "424B3", "424B5", "FWP", "497", "497K", "NPORT-P", "N-CSR", "N-CSRS", "13F-HR",
    "13F-NT", "3", "4", "5",
];

/// What the rules look at.
#[derive(Debug, Clone, Copy, Default)]
pub struct LeadFacts<'a> {
    pub title: Option<&'a str>,
    pub snippet: Option<&'a str>,
    pub filing_cik: Option<u64>,
    pub filing_form: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleOutcome {
    Follow(&'static str),
    Skip(&'static str),
    AskModel,
}

pub fn rule(lead: &LeadFacts<'_>, company_cik: Option<u64>) -> RuleOutcome {
    let base = lead.filing_form.map(|f| f.trim().trim_end_matches("/A"));
    let own = lead.filing_cik.is_some() && lead.filing_cik == company_cik;
    let own_report = |b: &str| {
        OWN_REPORTS.iter().any(|f| f.eq_ignore_ascii_case(b))
            || b.to_ascii_uppercase().starts_with("EX-99")
    };
    if own && base.is_some_and(own_report) {
        return RuleOutcome::Follow("the company's own report");
    }
    if let Some(base) = base
        && NOISE_FORMS.iter().any(|f| f.eq_ignore_ascii_case(base))
    {
        return RuleOutcome::Skip(if own {
            "insider trade form; read by code, not a model"
        } else {
            "filing form that only mentions the company"
        });
    }
    let blank = |s: Option<&str>| s.is_none_or(|s| s.trim().is_empty());
    if blank(lead.title) && blank(lead.snippet) {
        return RuleOutcome::Skip("no title or text to judge");
    }
    RuleOutcome::AskModel
}

/// Leads with the same key say the same thing (bot reposts, one headline under two URLs),
/// so one label serves them all.
pub fn text_key(title: Option<&str>, snippet: Option<&str>) -> String {
    let words = |s: Option<&str>| {
        s.unwrap_or_default()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect::<Vec<_>>()
            .join(" ")
    };
    format!("{}|{}", words(title), words(snippet))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Subject {
    /// The company itself, its products, subsidiaries or people.
    Company,
    /// A competitor, partner, customer or industry development that bears on the company.
    Market,
    /// A different thing with a similar name, or a passing mention.
    Other,
    Unrelated,
}

impl Subject {
    pub const ALL: [Subject; 4] = [
        Subject::Company,
        Subject::Market,
        Subject::Other,
        Subject::Unrelated,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Subject::Company => "company",
            Subject::Market => "market",
            Subject::Other => "other",
            Subject::Unrelated => "unrelated",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    News,
    Analysis,
    Opinion,
    PressRelease,
    Filing,
    Discussion,
    /// Not reporting or argument: quote pages, job ads, product or download pages, tutorials.
    Listing,
    Other,
}

impl Kind {
    pub const ALL: [Kind; 8] = [
        Kind::News,
        Kind::Analysis,
        Kind::Opinion,
        Kind::PressRelease,
        Kind::Filing,
        Kind::Discussion,
        Kind::Listing,
        Kind::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::News => "news",
            Kind::Analysis => "analysis",
            Kind::Opinion => "opinion",
            Kind::PressRelease => "press_release",
            Kind::Filing => "filing",
            Kind::Discussion => "discussion",
            Kind::Listing => "listing",
            Kind::Other => "other",
        }
    }
}

/// The model's answer for one batch, exactly as the output schema allows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawLabels {
    pub leads: Vec<RawLabel>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawLabel {
    pub lead_id: i64,
    pub subject: Subject,
    pub kind: Kind,
    /// Open questions the article is worth reading for.
    pub question_ids: Vec<i64>,
    /// Worth reading regardless of the questions, if widely reported.
    pub general: bool,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Labels {
    pub subject: Subject,
    pub kind: Kind,
    pub question_ids: Vec<i64>,
    pub general: bool,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct Checked {
    pub labels: Vec<(i64, Labels)>,
    /// Offered leads the answer left out; they stay unscreened and are offered again.
    pub missing: Vec<i64>,
    pub rejected: Vec<String>,
}

/// Keeps labels for offered leads only, once each, with known question ids.
pub fn validate(raw: &RawLabels, offered: &[i64], questions: &[i64]) -> Checked {
    let mut out = Checked::default();
    let mut seen = HashSet::new();
    for l in &raw.leads {
        if !offered.contains(&l.lead_id) {
            out.rejected.push(format!("unknown lead id {}", l.lead_id));
            continue;
        }
        if !seen.insert(l.lead_id) {
            out.rejected
                .push(format!("duplicate lead id {}", l.lead_id));
            continue;
        }
        let mut question_ids: Vec<i64> = l
            .question_ids
            .iter()
            .copied()
            .filter(|q| questions.contains(q))
            .collect();
        question_ids.sort_unstable();
        question_ids.dedup();
        out.labels.push((
            l.lead_id,
            Labels {
                subject: l.subject,
                kind: l.kind,
                question_ids,
                general: l.general,
                reason: clean_reason(&l.reason),
            },
        ));
    }
    out.missing = offered
        .iter()
        .copied()
        .filter(|id| !seen.contains(id))
        .collect();
    out
}

fn clean_reason(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_REASON_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Follow,
    Skip,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Follow => "follow",
            Verdict::Skip => "skip",
        }
    }
}

/// Followed when it is worth reading for an open question, or as general news. Whether a
/// general story is read depends on how widely it is reported, which grouping counts later.
pub fn decide(l: &Labels) -> Verdict {
    let on_topic = matches!(l.subject, Subject::Company | Subject::Market);
    if on_topic && l.kind != Kind::Listing && (l.general || !l.question_ids.is_empty()) {
        Verdict::Follow
    } else {
        Verdict::Skip
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts<'a>(title: Option<&'a str>, form: Option<&'a str>, cik: Option<u64>) -> LeadFacts<'a> {
        LeadFacts {
            title,
            snippet: None,
            filing_cik: cik,
            filing_form: form,
        }
    }

    #[test]
    fn rules() {
        let own = facts(Some("10-Q"), Some("10-Q"), Some(789019));
        assert!(matches!(rule(&own, Some(789019)), RuleOutcome::Follow(_)));
        let release = facts(Some("EX-99.1"), Some("EX-99.1"), Some(789019));
        assert!(matches!(
            rule(&release, Some(789019)),
            RuleOutcome::Follow(_)
        ));
        let others = facts(Some("EX-99.1"), Some("EX-99.1"), Some(1));
        assert_eq!(rule(&others, Some(789019)), RuleOutcome::AskModel);
        let own_4 = facts(Some("4"), Some("4"), Some(789019));
        assert!(matches!(rule(&own_4, Some(789019)), RuleOutcome::Skip(_)));
        let proposal = facts(Some("PX14A6G"), Some("PX14A6G"), Some(789019));
        assert_eq!(rule(&proposal, Some(789019)), RuleOutcome::AskModel);
        let note = facts(Some("424B2 by a bank"), Some("424B2"), Some(1));
        assert!(matches!(rule(&note, Some(789019)), RuleOutcome::Skip(_)));
        let amended = facts(Some("x"), Some("N-CSR/A"), Some(1));
        assert!(matches!(rule(&amended, Some(789019)), RuleOutcome::Skip(_)));
        let blank = LeadFacts {
            title: Some("  "),
            ..Default::default()
        };
        assert!(matches!(rule(&blank, None), RuleOutcome::Skip(_)));
        let other_8k = facts(Some("8-K by a partner"), Some("8-K"), Some(1));
        assert_eq!(rule(&other_8k, Some(789019)), RuleOutcome::AskModel);
        let news = LeadFacts {
            snippet: Some("post text"),
            ..Default::default()
        };
        assert_eq!(rule(&news, None), RuleOutcome::AskModel);
    }

    #[test]
    fn copies_share_a_key() {
        let a = text_key(Some("Klassisches Outlook bleibt!"), Some("Bis 2035 "));
        let b = text_key(Some("klassisches  outlook bleibt"), Some("bis 2035"));
        assert_eq!(a, b);
        assert_ne!(
            a,
            text_key(Some("Klassisches Outlook bleibt bis 2035"), None)
        );
    }

    fn label(subject: Subject, kind: Kind, general: bool, question_ids: &[i64]) -> Labels {
        Labels {
            subject,
            kind,
            question_ids: question_ids.to_vec(),
            general,
            reason: String::new(),
        }
    }

    #[test]
    fn verdicts() {
        use Kind::*;
        use Subject::*;
        assert_eq!(decide(&label(Company, News, true, &[])), Verdict::Follow);
        assert_eq!(
            decide(&label(Market, Analysis, false, &[1])),
            Verdict::Follow
        );
        assert_eq!(decide(&label(Company, News, false, &[])), Verdict::Skip);
        assert_eq!(decide(&label(Company, Listing, true, &[1])), Verdict::Skip);
        assert_eq!(
            decide(&label(Subject::Other, News, true, &[1])),
            Verdict::Skip
        );
    }

    fn raw(lead_id: i64, question_ids: &[i64]) -> RawLabel {
        RawLabel {
            lead_id,
            subject: Subject::Company,
            kind: Kind::News,
            question_ids: question_ids.to_vec(),
            general: false,
            reason: "r\u{7}".into(),
        }
    }

    #[test]
    fn validation() {
        let leads = vec![raw(1, &[8, 7, 99, 7]), raw(1, &[]), raw(42, &[])];
        let c = validate(&RawLabels { leads }, &[1, 2], &[7, 8]);
        assert_eq!(c.labels.len(), 1);
        assert_eq!(c.labels[0].1.question_ids, vec![7, 8]);
        assert_eq!(c.labels[0].1.reason, "r");
        assert_eq!(c.rejected.len(), 2);
        assert_eq!(c.missing, vec![2]);
    }
}
