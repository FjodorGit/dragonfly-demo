//! Publisher URLs behind Google News links, from the undocumented endpoint Google's own page
//! uses. Each link costs one page fetch for its signature; one POST then decodes a whole batch.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use reqwest::{RequestBuilder, StatusCode, header};
use serde_json::{Value, json};
use url::Url;

use super::http::{Http, Pacer, Result, SourceError};

/// The feed's own link form; `/articles/<id>` carries the signature too, in a page twice the size.
const ARTICLE_URL: &str = "https://news.google.com/rss/articles/";
const LOCALE: [(&str, &str); 3] = [("hl", "en-US"), ("gl", "US"), ("ceid", "US:en")];
const BATCH_URL: &str = "https://news.google.com/_/DotsSplashUi/data/batchexecute";
const RPC: &str = "Fbv4je";
/// Marks Google's consent page as answered; without it the EU gets that page instead.
const CONSENT_COOKIE: &str = "SOCS=CAI";
/// At two seconds Google refused the 20th page.
const INTERVAL: Duration = Duration::from_secs(10);

pub struct GoogleResolver {
    http: Http,
    pacer: Pacer,
    /// Set once Google refuses; nothing is sent after that.
    refused: AtomicBool,
}

#[derive(Debug, Clone, PartialEq)]
struct Signed {
    id: String,
    timestamp: i64,
    signature: String,
}

/// One entry per link, in order. None: not tried, because Google had started refusing requests.
pub struct Batch {
    pub urls: Vec<Option<Result<Url>>>,
    pub rate_limited: bool,
}

impl GoogleResolver {
    pub fn new(http: Http) -> Self {
        GoogleResolver {
            http,
            pacer: Pacer::new(INTERVAL),
            refused: AtomicBool::new(false),
        }
    }

    /// Fails as a whole only when the decoding request fails.
    pub async fn resolve(&self, links: &[Url]) -> Result<Batch> {
        let mut rate_limited = self.refused.load(Ordering::Relaxed);
        let mut signed = Vec::with_capacity(links.len());
        for link in links {
            signed.push(if rate_limited {
                None
            } else {
                match self.sign(link).await {
                    Err(SourceError::RateLimited(_)) => {
                        rate_limited = true;
                        self.refused.store(true, Ordering::Relaxed);
                        None
                    }
                    s => Some(s),
                }
            });
        }

        let calls: Vec<&Signed> = signed.iter().flatten().flatten().collect();
        let mut decoded = if calls.is_empty() {
            HashMap::new()
        } else {
            self.decode(&calls).await?
        };
        let mut tag = 0;
        let urls = signed
            .into_iter()
            .map(|s| {
                Some(s?.and_then(|_| {
                    tag += 1;
                    decoded
                        .remove(&tag)
                        .ok_or_else(|| SourceError::parse(BATCH_URL, "no URL for this link"))
                }))
            })
            .collect();
        Ok(Batch { urls, rate_limited })
    }

    async fn sign(&self, link: &Url) -> Result<Signed> {
        let id = article_id(link)
            .ok_or_else(|| SourceError::parse(link.as_str(), "not a Google News article link"))?;
        let url = format!("{ARTICLE_URL}{id}");
        self.pacer.wait().await;
        let page = send(self.http.get(&url).query(&LOCALE)).await?;
        signature(id, &page).ok_or_else(|| SourceError::parse(url, "no signature in the page"))
    }

    async fn decode(&self, calls: &[&Signed]) -> Result<HashMap<usize, Url>> {
        self.pacer.wait().await;
        let form = [("f.req", request(calls))];
        let body = send(self.http.post(BATCH_URL).form(&form)).await?;
        parse(&body)
    }
}

/// Never retries: a refusal, as 429 or a redirect to the CAPTCHA page, must end the run.
async fn send(request: RequestBuilder) -> Result<String> {
    let resp = request
        .header(header::COOKIE, CONSENT_COOKIE)
        .send()
        .await?;
    let (status, url) = (resp.status(), resp.url());
    if status == StatusCode::TOO_MANY_REQUESTS || url.path().starts_with("/sorry") {
        return Err(SourceError::RateLimited(url.to_string()));
    }
    if !status.is_success() {
        return Err(SourceError::Status {
            status,
            url: url.to_string(),
        });
    }
    Ok(resp.text().await?)
}

fn article_id(link: &Url) -> Option<&str> {
    if link.host_str() != Some("news.google.com") {
        return None;
    }
    let mut segments = link.path_segments()?.skip_while(|s| *s != "articles");
    segments.next()?;
    segments.next().filter(|s| !s.is_empty())
}

fn signature(id: &str, page: &str) -> Option<Signed> {
    Some(Signed {
        id: id.to_string(),
        timestamp: attribute(page, "data-n-a-ts")?.parse().ok()?,
        signature: attribute(page, "data-n-a-sg")?.to_string(),
    })
}

fn attribute<'a>(page: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = page.split_once(&format!("{name}=\""))?;
    let (value, _) = rest.split_once('"')?;
    (!value.is_empty()).then_some(value)
}

/// Calls are tagged 1, 2, ... so answers can be matched whatever their order.
fn request(calls: &[&Signed]) -> String {
    let calls: Vec<Value> = calls
        .iter()
        .enumerate()
        .map(|(i, s)| {
            // Copied from the browser's request; only the last three values vary.
            let args = json!([
                "garturlreq",
                [
                    [
                        "X",
                        "X",
                        ["X", "X"],
                        null,
                        null,
                        1,
                        1,
                        "US:en",
                        null,
                        1,
                        null,
                        null,
                        null,
                        null,
                        null,
                        0,
                        1
                    ],
                    "X",
                    "X",
                    1,
                    [1, 1, 1],
                    1,
                    1,
                    null,
                    0,
                    0,
                    null,
                    0
                ],
                s.id,
                s.timestamp,
                s.signature
            ]);
            json!([RPC, args.to_string(), null, (i + 1).to_string()])
        })
        .collect();
    json!([calls]).to_string()
}

/// The body is `)]}'` followed by JSON arrays, possibly chunked with lengths on their own lines.
fn parse(body: &str) -> Result<HashMap<usize, Url>> {
    let mut urls = HashMap::new();
    let mut answers = 0;
    for line in body.lines().filter(|l| l.starts_with('[')) {
        let Ok(Value::Array(rows)) = serde_json::from_str(line) else {
            continue;
        };
        for row in rows.iter().filter(|r| r[0] == "wrb.fr" && r[1] == RPC) {
            answers += 1;
            let Some(tag) = row
                .as_array()
                .and_then(|r| r.last())
                .and_then(Value::as_str)
                .and_then(|t| t.parse().ok())
            else {
                continue;
            };
            let url = row[2]
                .as_str()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .filter(|v| v[0] == "garturlres")
                .and_then(|v| Url::parse(v[1].as_str()?).ok())
                .filter(|u| u.host_str() != Some("news.google.com"));
            if let Some(url) = url {
                urls.insert(tag, url);
            }
        }
    }
    if answers == 0 {
        return Err(SourceError::parse(BATCH_URL, "no answers in the response"));
    }
    Ok(urls)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_from_links() {
        let id = |s: &str| article_id(&Url::parse(s).unwrap()).map(str::to_string);
        assert_eq!(
            id("https://news.google.com/rss/articles/CBMiX?oc=5").as_deref(),
            Some("CBMiX")
        );
        assert_eq!(id("https://news.google.com/topics/CAA"), None);
        assert_eq!(id("https://example.com/articles/CBMiX"), None);
    }

    #[test]
    fn signature_from_page() {
        let page = r#"<c-wiz><div data-n-a-id="CBMiX" data-n-a-ts="1797412345" data-n-a-sg="AbC_-9"></div>"#;
        assert_eq!(
            signature("CBMiX", page),
            Some(Signed {
                id: "CBMiX".into(),
                timestamp: 1797412345,
                signature: "AbC_-9".into(),
            })
        );
        assert_eq!(signature("CBMiX", "<html>consent</html>"), None);
    }

    #[test]
    fn answers_are_matched_by_tag() {
        let urls = parse(include_str!("fixtures/google_batchexecute.txt")).unwrap();
        assert_eq!(urls.len(), 4);
        assert_eq!(urls[&1].host_str(), Some("arstechnica.com"));
        assert_eq!(urls[&4].host_str(), Some("www.bloomberg.com"));
        // Sent with a wrong signature.
        assert!(!urls.contains_key(&2));
        assert!(parse("<html>blocked</html>").is_err());
    }

    #[tokio::test]
    #[ignore = "live network"]
    async fn live_batch() {
        let links: Vec<Url> =
            crate::sources::google_news::parse(include_str!("fixtures/google_news.xml"))
                .unwrap()
                .into_iter()
                .map(|l| l.url)
                .take(3)
                .collect();
        let batch = GoogleResolver::new(Http::new("dragonfly/0.1").unwrap())
            .resolve(&links)
            .await
            .unwrap();
        assert!(!batch.rate_limited);
        for url in batch.urls {
            assert_ne!(url.unwrap().unwrap().host_str(), Some("news.google.com"));
        }
    }
}
