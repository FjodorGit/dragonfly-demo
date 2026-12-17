//! Bluesky post search via the public AppView. No key.

use std::collections::HashSet;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use domain::lead::{EntryPoint, Lead, Query};
use serde::Deserialize;
use url::Url;

use super::http::{Found, Http, Pacer, Page, Result, SourceError};

const SEARCH_URL: &str = "https://api.bsky.app/xrpc/app.bsky.feed.searchPosts";
const POST_URL: &str = "https://bsky.app/profile";
const LINK_FACET: &str = "app.bsky.richtext.facet#link";
const MAX_PAGE: usize = 100;

pub struct Bluesky {
    http: Http,
    pacer: Pacer,
}

impl Bluesky {
    pub fn new(http: Http) -> Self {
        Bluesky {
            http,
            pacer: Pacer::new(Duration::from_secs(1)),
        }
    }

    pub async fn search(&self, query: &Query, pages: &mut Vec<Page>) -> Result<Found> {
        let mut leads = Vec::new();
        let mut posts = HashSet::new();
        let mut until = None;
        loop {
            let size = (query.limit - posts.len()).min(MAX_PAGE);
            let mut params = vec![
                ("q", query.quoted_terms()),
                ("sort", "latest".to_string()),
                ("limit", size.to_string()),
            ];
            if let Some(since) = query.since {
                params.push(("since", timestamp(since)));
            }
            if let Some(until) = until {
                params.push(("until", timestamp(until)));
            }
            self.pacer.wait().await;
            let body = self
                .http
                .record(self.http.get(SEARCH_URL).query(&params), pages)
                .await?;
            let page = page(body)?;
            let before = posts.len();
            for (uri, found) in page.posts {
                if posts.insert(uri) {
                    leads.extend(found);
                }
            }
            let left = page.total.saturating_sub(posts.len());
            // The cursor needs an account; the oldest post's time pages as well.
            match page.oldest {
                Some(oldest) if page.full && posts.len() > before && posts.len() < query.limit => {
                    until = Some(oldest + TimeDelta::seconds(1));
                }
                Some(oldest) if page.full && left > 0 => {
                    return Ok(Found {
                        leads,
                        missed: Some(format!("about {left} posts before {}", timestamp(oldest))),
                    });
                }
                _ => return Ok(leads.into()),
            }
        }
    }
}

fn timestamp(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

struct PostPage {
    /// Each post with its leads.
    posts: Vec<(String, Vec<Lead>)>,
    oldest: Option<DateTime<Utc>>,
    total: usize,
    /// More may follow.
    full: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Response {
    posts: Vec<Post>,
    hits_total: Option<usize>,
    cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Post {
    uri: String,
    author: Author,
    record: Record,
    like_count: Option<u32>,
    repost_count: Option<u32>,
    indexed_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
struct Author {
    handle: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    text: Option<String>,
    created_at: Option<DateTime<Utc>>,
    langs: Option<Vec<String>>,
    facets: Option<Vec<Facet>>,
    embed: Option<Embed>,
}

#[derive(Deserialize)]
struct Facet {
    features: Vec<Feature>,
}

#[derive(Deserialize)]
struct Feature {
    #[serde(rename = "$type")]
    kind: String,
    uri: Option<String>,
}

#[derive(Deserialize)]
struct Embed {
    external: Option<External>,
    media: Option<Media>,
}

#[derive(Deserialize)]
struct Media {
    external: Option<External>,
}

#[derive(Deserialize)]
struct External {
    uri: String,
    title: Option<String>,
}

/// Each external link in a post is a lead with the post as `via`;
/// a post without links is its own lead.
fn page(body: &str) -> Result<PostPage> {
    let response: Response =
        serde_json::from_str(body).map_err(|e| SourceError::parse(SEARCH_URL, e))?;
    let mut out = PostPage {
        posts: Vec::with_capacity(response.posts.len()),
        oldest: response
            .posts
            .iter()
            .filter_map(|p| p.record.created_at.min(p.indexed_at).or(p.indexed_at))
            .min(),
        total: response.hits_total.unwrap_or(0),
        full: response.cursor.is_some(),
    };
    for post in response.posts {
        let mut leads = Vec::new();
        let rkey = post.uri.rsplit('/').next().unwrap_or_default();
        let web = Url::parse(&format!("{POST_URL}/{}/post/{rkey}", post.author.handle))
            .map_err(|e| SourceError::parse(SEARCH_URL, e))?;

        let mut links: Vec<(Url, Option<String>)> = Vec::new();
        let mut add = |raw: &str, title: Option<&String>| {
            let Ok(url) = Url::parse(raw) else { return };
            if url
                .host_str()
                .is_some_and(|h| h == "bsky.app" || h.ends_with(".bsky.app"))
            {
                return;
            }
            match links.iter_mut().find(|(u, _)| *u == url) {
                Some(entry) => entry.1 = entry.1.take().or(title.cloned()),
                None => links.push((url, title.cloned())),
            }
        };
        if let Some(embed) = &post.record.embed {
            let externals = embed
                .external
                .iter()
                .chain(embed.media.iter().filter_map(|m| m.external.as_ref()));
            for e in externals {
                add(&e.uri, e.title.as_ref());
            }
        }
        let facet_links = post
            .record
            .facets
            .iter()
            .flatten()
            .flat_map(|f| &f.features);
        for feature in facet_links.filter(|f| f.kind == LINK_FACET) {
            if let Some(uri) = &feature.uri {
                add(uri, None);
            }
        }

        let targets = if links.is_empty() {
            vec![(web.clone(), None)]
        } else {
            links
        };
        for (url, title) in targets {
            let mut lead = if url == web {
                Lead::new(EntryPoint::Bluesky, url)
            } else {
                Lead {
                    via: Some(web.clone()),
                    ..Lead::new(EntryPoint::Bluesky, url)
                }
            };
            lead.title = title;
            lead.snippet = post.record.text.clone().filter(|t| !t.is_empty());
            lead.author = Some(post.author.handle.clone());
            lead.published_at = post.record.created_at.or(post.indexed_at);
            lead.language = post.record.langs.as_ref().and_then(|l| l.first().cloned());
            lead.engagement = match (post.like_count, post.repost_count) {
                (None, None) => None,
                (l, r) => Some(l.unwrap_or(0) + r.unwrap_or(0)),
            };
            leads.push(lead);
        }
        out.posts.push((post.uri.clone(), leads));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fixture() {
        let page = page(include_str!("fixtures/bluesky.json")).unwrap();
        assert!(page.oldest.is_some());
        let leads: Vec<Lead> = page.posts.into_iter().flat_map(|(_, l)| l).collect();
        assert!(!leads.is_empty());
        let linked = leads
            .iter()
            .find(|l| l.via.is_some())
            .expect("a post with a link");
        assert!(linked.via.as_ref().unwrap().as_str().starts_with(POST_URL));
        assert_ne!(linked.url.host_str(), Some("bsky.app"));
        assert!(leads.iter().any(|l| l.via.is_some() && l.title.is_some()));
        let bare = leads
            .iter()
            .find(|l| l.via.is_none())
            .expect("a post without a link");
        assert!(bare.url.as_str().starts_with(POST_URL));
        assert!(
            leads
                .iter()
                .all(|l| l.author.is_some() && l.published_at.is_some())
        );
    }

    #[tokio::test]
    #[ignore = "live network"]
    async fn live_search() {
        let bsky = Bluesky::new(crate::sources::http::test_http());
        let q = Query {
            phrase: "Microsoft".into(),
            since: None,
            limit: 5,
        };
        assert!(
            !bsky
                .search(&q, &mut Vec::new())
                .await
                .unwrap()
                .leads
                .is_empty()
        );
    }
}
