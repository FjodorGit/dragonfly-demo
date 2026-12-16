use serde::{Deserialize, Serialize};
use url::Url;

/// What entity resolution knows about a company. Used for search terms, not evidence.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CompanyProfile {
    pub name: String,
    pub aliases: Vec<String>,
    pub wikidata_id: Option<String>,
    pub cik: Option<u64>,
    pub tickers: Vec<String>,
    pub websites: Vec<Url>,
    pub related: Vec<RelatedEntity>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelatedEntity {
    pub name: String,
    pub relation: Relation,
    pub wikidata_id: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// Number of Wikipedia editions with an article: a rough popularity signal.
    #[serde(default)]
    pub sitelinks: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Relation {
    Product,
    Subsidiary,
    Parent,
    Executive,
    BoardMember,
    Founder,
    Industry,
    /// Not in Wikidata: from a filing or proposed by a model.
    Competitor,
    Partner,
    /// A reporting segment named in a filing; context for questions, not a search term.
    Segment,
    /// In the proxy statement's compensation peer group; context, not a search term.
    Peer,
}

impl Relation {
    pub const ALL: [Relation; 11] = [
        Relation::Product,
        Relation::Subsidiary,
        Relation::Parent,
        Relation::Executive,
        Relation::BoardMember,
        Relation::Founder,
        Relation::Industry,
        Relation::Competitor,
        Relation::Partner,
        Relation::Segment,
        Relation::Peer,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Relation::Product => "product",
            Relation::Subsidiary => "subsidiary",
            Relation::Parent => "parent",
            Relation::Executive => "executive",
            Relation::BoardMember => "board_member",
            Relation::Founder => "founder",
            Relation::Industry => "industry",
            Relation::Competitor => "competitor",
            Relation::Partner => "partner",
            Relation::Segment => "segment",
            Relation::Peer => "peer",
        }
    }

    pub fn parse(name: &str) -> Option<Relation> {
        Relation::ALL.into_iter().find(|r| r.as_str() == name)
    }
}
