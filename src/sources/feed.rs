//! A followed source's own feed: RSS 2.0, RSS 1.0 or Atom. Polling keeps the items that name
//! the company; discovery reads the feed the home page announces, else a few usual paths.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use domain::lead::{EntryPoint, Lead, Query};
use quick_xml::events::Event;
use quick_xml::{Reader, XmlVersion};
use url::Url;

use super::http::{Found, Http, Page, Result, SourceError};
use super::web::Web;

const USUAL_PATHS: [&str; 4] = ["/feed", "/rss", "/feed.xml", "/rss.xml"];

pub struct Feeds {
    web: Arc<Web>,
}

impl Feeds {
    pub fn new(open: Http, contact: Http) -> Self {
        Feeds {
            web: Arc::new(Web::new(open, contact)),
        }
    }

    /// Items since `query.since` that name one of `names`.
    pub async fn poll(
        &self,
        query: &Query,
        names: &[String],
        pages: &mut Vec<Page>,
    ) -> Result<Found> {
        let url = Url::parse(&query.phrase).map_err(|e| SourceError::parse(&query.phrase, e))?;
        let body = self.get(&url, pages).await?;
        let items = parse(&body).ok_or_else(|| SourceError::parse(url.as_str(), "not a feed"))?;
        Ok(items
            .into_iter()
            .filter(|i| {
                query
                    .since
                    .is_none_or(|s| i.published.is_none_or(|p| p >= s))
            })
            .filter(|i| {
                names
                    .iter()
                    .any(|n| mentions(&i.title, n) || mentions(&i.summary, n))
            })
            .filter_map(|i| {
                let mut lead = Lead::new(EntryPoint::Feed, url.join(&i.link).ok()?);
                lead.title = Some(i.title).filter(|t| !t.is_empty());
                lead.snippet = Some(i.summary).filter(|s| !s.is_empty());
                lead.published_at = i.published;
                Some(lead)
            })
            .collect::<Vec<_>>()
            .into())
    }

    /// The site's feed, if it has one we may read.
    pub async fn discover(&self, site: &str) -> Option<Url> {
        let home = Url::parse(&format!("https://{site}/")).ok()?;
        let mut tries = Vec::new();
        if let Ok(page) = self.get(&home, &mut Vec::new()).await {
            tries.extend(domain::sources::announced_feed(&page, &home));
        }
        tries.extend(USUAL_PATHS.iter().filter_map(|p| home.join(p).ok()));
        for url in tries {
            if let Ok(body) = self.get(&url, &mut Vec::new()).await
                && parse(&body).is_some_and(|items| !items.is_empty())
            {
                return Some(url);
            }
        }
        None
    }

    async fn get(&self, url: &Url, pages: &mut Vec<Page>) -> Result<String> {
        if !self.web.allowed(url).await {
            return Err(SourceError::parse(url.as_str(), "robots.txt disallows it"));
        }
        let f = self.web.fetch(url).await;
        if let Some(e) = f.error {
            return Err(SourceError::parse(url.as_str(), e));
        }
        pages.push(Page {
            url: url.to_string(),
            body: f.body.clone(),
        });
        match f.status {
            Some(200..=299) => Ok(f.body),
            s => Err(SourceError::parse(url.as_str(), format!("HTTP {s:?}"))),
        }
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Item {
    pub title: String,
    pub link: String,
    pub summary: String,
    pub published: Option<DateTime<Utc>>,
}

/// The items of an RSS or Atom feed; None if the body is no feed.
pub fn parse(xml: &str) -> Option<Vec<Item>> {
    let mut reader = Reader::from_str(xml);
    let (mut items, mut feed) = (Vec::new(), false);
    let mut item: Option<Item> = None;
    let mut text = String::new();
    loop {
        match reader.read_event().ok()? {
            Event::Start(e) | Event::Empty(e) => {
                let name = e.local_name().as_ref().to_string();
                feed |= matches!(name.as_str(), "rss" | "RDF" | "feed");
                match name.as_str() {
                    "item" | "entry" => item = Some(Item::default()),
                    "link" => {
                        let attr = |key: &str| {
                            e.attributes()
                                .flatten()
                                .find(|a| a.key.local_name().as_ref() == key)
                                .and_then(|a| {
                                    a.normalized_value(XmlVersion::Implicit1_0)
                                        .ok()
                                        .map(|v| v.into_owned())
                                })
                        };
                        let alternate = attr("rel").is_none_or(|r| r == "alternate");
                        if let (Some(i), Some(href), true) =
                            (item.as_mut(), attr("href"), alternate)
                        {
                            i.link = href;
                        }
                    }
                    _ => {}
                }
                text.clear();
            }
            Event::Text(t) => text.push_str(&t.xml10_content()),
            Event::CData(t) => text.push_str(&t.into_inner()),
            Event::GeneralRef(r) => match r.resolve_char_ref() {
                Ok(Some(c)) => text.push(c),
                _ => text.push_str(match &*r {
                    "amp" => "&",
                    "lt" => "<",
                    "gt" => ">",
                    "quot" => "\"",
                    "apos" => "'",
                    _ => "",
                }),
            },
            Event::End(e) => {
                let name = e.local_name().as_ref().to_string();
                if matches!(name.as_str(), "item" | "entry") {
                    items.extend(item.take().filter(|i| !i.link.is_empty()));
                } else if let Some(i) = item.as_mut() {
                    let value = text.trim();
                    match name.as_str() {
                        "title" => i.title = plain(value),
                        "link" if i.link.is_empty() => i.link = value.to_string(),
                        "description" | "summary" => i.summary = plain(value),
                        "content" if i.summary.is_empty() => i.summary = plain(value),
                        "pubDate" | "published" | "updated" | "date" if i.published.is_none() => {
                            i.published = DateTime::parse_from_rfc2822(value)
                                .or_else(|_| DateTime::parse_from_rfc3339(value))
                                .ok()
                                .map(|d| d.with_timezone(&Utc));
                        }
                        _ => {}
                    }
                }
                text.clear();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    feed.then_some(items)
}

/// Text without markup, on one line, at most 1000 characters.
fn plain(html: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in html.chars() {
        match c {
            '<' => tag = true,
            '>' => {
                tag = false;
                out.push(' ');
            }
            _ if !tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(1000)
        .collect()
}

/// Whether the text names it as a word, ignoring case.
fn mentions(text: &str, name: &str) -> bool {
    let (text, name) = (text.to_lowercase(), name.to_lowercase());
    text.match_indices(&name).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + name.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rss_and_atom_items() {
        let rss = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>T</title>
            <item><title>Microsoft &amp; OpenAI</title><link>https://a.com/1</link>
              <description><![CDATA[<p>Azure <b>grows</b></p>]]></description>
              <pubDate>Tue, 15 Dec 2026 10:00:00 GMT</pubDate></item>
            <item><title>No link</title></item></channel></rss>"#;
        let items = parse(rss).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Microsoft & OpenAI");
        assert_eq!(items[0].summary, "Azure grows");
        assert_eq!(
            items[0].published.unwrap().to_rfc3339(),
            "2026-12-15T10:00:00+00:00"
        );

        let atom = r#"<feed xmlns="http://www.w3.org/2005/Atom"><entry><title type="html">Copilot</title>
            <link rel="replies" href="https://b.com/c"/><link href="https://b.com/1"/>
            <updated>2026-12-16T08:00:00Z</updated><summary>S</summary></entry></feed>"#;
        let items = parse(atom).unwrap();
        assert_eq!(
            (items[0].link.as_str(), items[0].title.as_str()),
            ("https://b.com/1", "Copilot")
        );
        assert!(items[0].published.is_some());

        assert!(parse("<html><body>hi</body></html>").is_none());
    }

    #[test]
    fn names_match_as_words() {
        assert!(mentions("Why Microsoft's Azure grew", "Microsoft"));
        assert!(mentions("MSFT up", "msft"));
        assert!(!mentions("Microsofties gather", "Microsoft"));
    }
}
