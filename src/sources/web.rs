//! Fetching articles and filings from the open web: robots.txt per host, one request per
//! host at a time with a pause, and readable text from the HTML.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use texting_robots::Robot;
use tokio::sync::{Mutex, OnceCell};
use url::Url;

use super::http::{Http, Pacer};
use super::ten_k::html_to_text;

/// The token sites can address in robots.txt.
pub const ROBOTS_AGENT: &str = "dragonfly";
const HOST_INTERVAL: Duration = Duration::from_secs(2);
const MAX_BODY_BYTES: usize = 3_000_000;
/// Filings with inline XBRL run far larger than articles: a 10-Q is about 5 MB.
const MAX_FILING_BODY_BYTES: usize = 40_000_000;
const ROBOTS_TIMEOUT: Duration = Duration::from_secs(10);
/// The SEC rejects requests without a contact; nobody else gets it.
const CONTACT_HOST: &str = "sec.gov";

/// A response as received. `status` is None when none arrived.
#[derive(Debug, Clone, Default)]
pub struct Fetched {
    pub final_url: Option<String>,
    pub status: Option<u16>,
    pub content_type: Option<String>,
    pub body: String,
    pub error: Option<String>,
}

type Robots = Arc<OnceCell<Option<Robot>>>;

pub struct Web {
    /// Neutral user agent, for publishers.
    open: Http,
    /// User agent with a contact, for the SEC.
    contact: Http,
    pacers: Mutex<HashMap<String, Arc<Pacer>>>,
    robots: Mutex<HashMap<String, Robots>>,
}

impl Web {
    pub fn new(open: Http, contact: Http) -> Self {
        Web {
            open,
            contact,
            pacers: Mutex::new(HashMap::new()),
            robots: Mutex::new(HashMap::new()),
        }
    }

    async fn pacer(&self, host: &str) -> Arc<Pacer> {
        self.pacers
            .lock()
            .await
            .entry(host.to_string())
            .or_insert_with(|| Arc::new(Pacer::new(HOST_INTERVAL)))
            .clone()
    }

    /// RFC 9309: a missing robots.txt allows everything; one that cannot be read
    /// (5xx, network failure) allows nothing.
    pub async fn allowed(&self, url: &Url) -> bool {
        let Some(host) = url.host_str() else {
            return false;
        };
        let origin = url.origin().ascii_serialization();
        let cell = self
            .robots
            .lock()
            .await
            .entry(origin.clone())
            .or_default()
            .clone();
        let robot = cell
            .get_or_init(|| async {
                self.pacer(host).await.wait().await;
                let fetched = self
                    .get_raw(&format!("{origin}/robots.txt"), ROBOTS_TIMEOUT)
                    .await;
                match fetched.status? {
                    200..=299 if fetched.error.is_none() => {
                        Robot::new(ROBOTS_AGENT, fetched.body.as_bytes()).ok()
                    }
                    429 => None,
                    400..=499 => Robot::new(ROBOTS_AGENT, b"").ok(),
                    _ => None,
                }
            })
            .await;
        robot.as_ref().is_some_and(|r| r.allowed(url.as_str()))
    }

    /// One GET, paced per host, without retries: the status is the answer.
    pub async fn fetch(&self, url: &Url) -> Fetched {
        if let Some(host) = url.host_str() {
            self.pacer(host).await.wait().await;
        }
        self.get_raw(url.as_str(), Duration::from_secs(60)).await
    }

    async fn get_raw(&self, url: &str, timeout: Duration) -> Fetched {
        let host = Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
            .unwrap_or_default();
        let sec = host == CONTACT_HOST || host.ends_with(&format!(".{CONTACT_HOST}"));
        let http = if sec { &self.contact } else { &self.open };
        let max = if sec {
            MAX_FILING_BODY_BYTES
        } else {
            MAX_BODY_BYTES
        };
        let request = http.get(url).timeout(timeout).header(
            reqwest::header::ACCEPT,
            "text/html,application/xhtml+xml;q=0.9,*/*;q=0.5",
        );
        let mut resp = match request.send().await {
            Ok(r) => r,
            Err(e) => {
                return Fetched {
                    error: Some(e.to_string()),
                    ..Default::default()
                };
            }
        };
        let mut out = Fetched {
            final_url: Some(resp.url().to_string()),
            status: Some(resp.status().as_u16()),
            content_type: resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string),
            ..Default::default()
        };
        if resp.content_length().is_some_and(|n| n > max as u64) {
            out.error = Some("body too large".into());
            return out;
        }
        let mut bytes = Vec::new();
        loop {
            match resp.chunk().await {
                Ok(Some(chunk)) if chunk.len() <= max - bytes.len() => {
                    bytes.extend_from_slice(&chunk)
                }
                Ok(Some(_)) => {
                    out.error = Some("body too large".into());
                    return out;
                }
                Ok(None) => break,
                Err(e) => {
                    out.error = Some(e.to_string());
                    return out;
                }
            }
        }
        let mut body = decode(&bytes, out.content_type.as_deref());
        body.retain(|c| c != '\0');
        if body.len() > max {
            out.error = Some("decoded body too large".into());
        } else {
            out.body = body;
        }
        out
    }
}

/// A body as text: the header's charset, else UTF-8 if the bytes are valid, else the charset the
/// page declares, else Windows-1252 (what EDGAR filings without a declaration mostly are).
pub fn decode(bytes: &[u8], content_type: Option<&str>) -> String {
    let label = |s: &str| {
        let lower = s.to_ascii_lowercase();
        let at = lower.find("charset=")? + "charset=".len();
        let rest = lower[at..].trim_start_matches(['"', '\'']);
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.')))
            .unwrap_or(rest.len());
        encoding_rs::Encoding::for_label(&rest.as_bytes()[..end])
    };
    if let Some(enc) = content_type.and_then(label) {
        return enc.decode(bytes).0.into_owned();
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]);
    let enc = label(&head).unwrap_or(encoding_rs::WINDOWS_1252);
    enc.decode(bytes).0.into_owned()
}

/// Readable text from a page.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Extracted {
    pub title: Option<String>,
    pub text: String,
}

/// The article body, by Mozilla's Readability algorithm. Empty when none was found.
pub fn article_text(html: &str, url: &str) -> Extracted {
    let cfg = dom_smoothie::Config {
        max_elements_to_parse: 20_000,
        ..Default::default()
    };
    let parsed = dom_smoothie::Readability::new(html, Some(url), Some(cfg))
        .ok()
        .and_then(|mut r| r.parse().ok());
    match parsed {
        Some(a) => Extracted {
            title: Some(a.title.trim().to_string()).filter(|t| !t.is_empty()),
            text: super::tidy(&a.text_content),
        },
        None => Extracted::default(),
    }
}

/// A filing is a whole document, not an article: all of its text.
pub fn filing_text(html: &str) -> Extracted {
    Extracted {
        title: None,
        text: html_to_text(html),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_the_article_not_the_furniture() {
        let paragraph = "Microsoft said on Tuesday that its cloud revenue grew faster than expected, \
                         driven by demand for AI services from enterprise customers. ";
        let html = format!(
            "<html><head><title>Cloud grows | Example</title></head><body>\
             <nav><a href='/'>Home</a><a href='/tech'>Tech</a></nav>\
             <article><h1>Cloud grows</h1><p>{}</p><p>{}</p></article>\
             <footer>Subscribe to our newsletter</footer></body></html>",
            paragraph.repeat(4),
            paragraph.repeat(3)
        );
        let e = article_text(&html, "https://example.com/a");
        assert!(e.text.contains("cloud revenue grew"));
        assert!(!e.text.contains("Subscribe to our newsletter"));
        assert!(e.text.len() > 500);
    }

    #[test]
    fn decodes_what_is_not_utf8() {
        let cp1252 = b"Microsoft\x92s 75\x9677";
        assert_eq!(
            decode(cp1252, Some("text/html")),
            "Microsoft\u{2019}s 75\u{2013}77"
        );
        let latin1 = b"<meta charset=\"iso-8859-1\">caf\xe9";
        assert!(decode(latin1, None).ends_with("caf\u{e9}"));
        assert_eq!(
            decode("caf\u{e9}".as_bytes(), Some("text/html")),
            "caf\u{e9}"
        );
        let declared = b"caf\xe9";
        assert_eq!(
            decode(declared, Some("text/html; charset=ISO-8859-1")),
            "caf\u{e9}"
        );
    }

    #[test]
    fn empty_page_gives_no_text() {
        assert!(
            article_text("<html><body></body></html>", "https://e.com")
                .text
                .is_empty()
        );
    }

    #[tokio::test]
    async fn concurrent_robots_checks_share_one_request_and_respect_rate_limits() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let requests = Arc::new(AtomicUsize::new(0));
        let count = requests.clone();
        let app = axum::Router::new().route(
            "/robots.txt",
            axum::routing::get(move || async move {
                count.fetch_add(1, Ordering::SeqCst);
                axum::http::StatusCode::TOO_MANY_REQUESTS
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}/a", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let http = Http::new("test").unwrap();
        let web = Web::new(http.clone(), http);
        assert_eq!(
            tokio::join!(web.allowed(&url), web.allowed(&url)),
            (false, false)
        );
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        server.abort();
    }

    #[test]
    fn robots_rules_apply_to_our_token() {
        let txt = b"User-agent: *\nDisallow: /private\n\nUser-agent: dragonfly\nDisallow: /news/\n";
        let r = Robot::new(ROBOTS_AGENT, txt).unwrap();
        assert!(!r.allowed("https://e.com/news/a"));
        assert!(r.allowed("https://e.com/private/a"));
        let empty = Robot::new(ROBOTS_AGENT, b"").unwrap();
        assert!(empty.allowed("https://e.com/anything"));
    }
}
