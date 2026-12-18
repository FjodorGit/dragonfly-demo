//! Which sources to trust: what kind of source each site is. Rules decide what the data shows
//! plainly (the company's own sites, government hosts, posts, link shorteners); a model judges the
//! rest from measured evidence; trust follows from the kind.

use std::fmt;

use serde::{Deserialize, Serialize};

pub const RULE_VERSION: &str = "tier/2";
/// Share of fetches that must end on another host for a site to be a relay.
const RELAY_SHARE: f64 = 0.8;
/// A relay sends readers to several hosts; a site that moved sends them to one.
const RELAY_HOSTS: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    /// The company's own reports and sites.
    Own,
    /// A regulator, court, government, or the body that measured something.
    Official,
    /// A publication that finds things out itself.
    Original,
    /// A publication that mostly reports what others found.
    Outlet,
    /// Rewrites others' stories, often automatically.
    Farm,
    /// Posts and personal blogs by anyone.
    Social,
    /// Not a source: a redirect, shortener or aggregator.
    Relay,
}

impl Tier {
    pub fn parse(s: &str) -> Option<Tier> {
        Some(match s.trim() {
            "own" => Tier::Own,
            "official" => Tier::Official,
            "original" => Tier::Original,
            "outlet" => Tier::Outlet,
            "farm" => Tier::Farm,
            "social" => Tier::Social,
            "relay" => Tier::Relay,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Own => "own",
            Tier::Official => "official",
            Tier::Original => "original",
            Tier::Outlet => "outlet",
            Tier::Farm => "farm",
            Tier::Social => "social",
            Tier::Relay => "relay",
        }
    }

    pub fn trust(self) -> Trust {
        match self {
            Tier::Own | Tier::Official => Trust::High,
            Tier::Original | Tier::Outlet => Trust::Medium,
            Tier::Farm | Tier::Social | Tier::Relay => Trust::Low,
        }
    }
}

impl fmt::Display for Tier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Trust {
    High,
    Medium,
    Low,
}

/// What is measured about a site before its kind is decided.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Evidence {
    pub site: String,
    pub documents: i64,
    pub posts: i64,
    /// Fetches that returned an article.
    pub fetched: i64,
    /// Of those, the ones that ended on another host, and how many hosts.
    pub redirected: i64,
    pub redirect_hosts: i64,
    /// Facts it gives that other sites give too, and of those, how many another site gave first.
    pub shared_facts: i64,
    pub repeated_facts: i64,
    /// Headlines and openings of its documents.
    pub examples: Vec<String>,
}

/// The kind of source, when a rule settles it; None leaves it to the model.
pub fn by_rule(e: &Evidence) -> Option<(Tier, String)> {
    let host = e.site.to_lowercase();
    let gov = host.split('.').any(|p| p == "gov" || p == "mil") || host.ends_with("europa.eu");
    if gov {
        return Some((Tier::Official, "a government host".into()));
    }
    if e.documents > 0 && e.posts * 2 > e.documents {
        return Some((
            Tier::Social,
            format!("{} of its {} documents are posts", e.posts, e.documents),
        ));
    }
    if e.fetched > 0
        && e.redirected as f64 >= RELAY_SHARE * e.fetched as f64
        && e.redirect_hosts >= RELAY_HOSTS as i64
    {
        return Some((
            Tier::Relay,
            format!(
                "{} of {} fetches ended on {} other hosts",
                e.redirected, e.fetched, e.redirect_hosts
            ),
        ));
    }
    None
}

/// Whether the site is one of the company's own: its website's domain or a host under it.
pub fn own_site(site: &str, websites: &[String]) -> bool {
    let site = site.trim_start_matches("www.").to_lowercase();
    websites.iter().any(|w| {
        let host = w
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .trim_start_matches("www.")
            .split('/')
            .next()
            .unwrap_or_default()
            .to_lowercase();
        !host.is_empty() && (site == host || site.ends_with(&format!(".{host}")))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn evidence(site: &str) -> Evidence {
        Evidence {
            site: site.into(),
            documents: 4,
            fetched: 4,
            ..Evidence::default()
        }
    }

    #[test]
    fn rules_settle_what_the_data_shows() {
        assert_eq!(by_rule(&evidence("www.ftc.gov")).unwrap().0, Tier::Official);
        assert_eq!(
            by_rule(&evidence("commission.europa.eu")).unwrap().0,
            Tier::Official
        );
        let posts = Evidence {
            posts: 3,
            ..evidence("bsky.app")
        };
        assert_eq!(by_rule(&posts).unwrap().0, Tier::Social);
        let shortener = Evidence {
            redirected: 4,
            redirect_hosts: 3,
            ..evidence("buff.ly")
        };
        assert_eq!(by_rule(&shortener).unwrap().0, Tier::Relay);
        let moved = Evidence {
            redirected: 4,
            redirect_hosts: 1,
            ..evidence("github.blog")
        };
        assert_eq!(by_rule(&moved), None);
        assert_eq!(by_rule(&evidence("govtech.com")), None);
    }

    #[test]
    fn own_sites_are_under_the_company_website() {
        let web = ["https://www.microsoft.com/".to_string()];
        assert!(own_site("techcommunity.microsoft.com", &web));
        assert!(own_site("microsoft.com", &web));
        assert!(!own_site("notmicrosoft.com", &web));
    }
}
