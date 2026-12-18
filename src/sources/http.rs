use domain::lead::Lead;
use std::time::Duration;

use reqwest::{RequestBuilder, StatusCode, header};
use tokio::sync::Mutex;
use tokio::time::{Instant, sleep, sleep_until};

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_ATTEMPTS: u32 = 3;

#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    #[error("request failed: {0}")]
    Request(#[from] reqwest::Error),
    #[error("HTTP {status} from {url}")]
    Status { status: StatusCode, url: String },
    #[error("rate limited by {0}")]
    RateLimited(String),
    #[error("unexpected response from {url}: {reason}")]
    Parse { url: String, reason: String },
    #[error("not found: {0}")]
    NotFound(String),
}

impl SourceError {
    pub fn parse(url: impl Into<String>, reason: impl ToString) -> Self {
        SourceError::Parse {
            url: url.into(),
            reason: reason.to_string(),
        }
    }
}

pub type Result<T> = std::result::Result<T, SourceError>;

/// A response body exactly as received.
#[derive(Debug, Clone)]
pub struct Page {
    pub url: String,
    pub body: String,
}

/// What a search returned, and what it had to leave out, in words.
#[derive(Debug, Default)]
pub struct Found {
    pub leads: Vec<Lead>,
    pub missed: Option<String>,
}

impl From<Vec<Lead>> for Found {
    fn from(leads: Vec<Lead>) -> Self {
        Found {
            leads,
            missed: None,
        }
    }
}

/// Shared client. Cheap to clone.
#[derive(Clone)]
pub struct Http {
    client: reqwest::Client,
}

impl Http {
    pub fn new(user_agent: &str) -> Result<Self> {
        Self::build(user_agent, reqwest::redirect::Policy::default())
    }

    /// Do not forward the contact address to publishers on a redirect.
    pub fn contact(user_agent: &str) -> Result<Self> {
        Self::build(
            user_agent,
            reqwest::redirect::Policy::custom(|attempt| {
                let url = attempt.url();
                if url.scheme() == "https"
                    && url.domain().is_some_and(|host| {
                        host == "sec.gov"
                            || host.ends_with(".sec.gov")
                            || host == "wikidata.org"
                            || host.ends_with(".wikidata.org")
                    })
                {
                    reqwest::redirect::Policy::default().redirect(attempt)
                } else {
                    attempt.stop()
                }
            }),
        )
    }

    fn build(user_agent: &str, redirects: reqwest::redirect::Policy) -> Result<Self> {
        let client = reqwest::Client::builder()
            .redirect(redirects)
            .user_agent(user_agent)
            .timeout(TIMEOUT)
            .gzip(true)
            .build()?;
        Ok(Http { client })
    }

    pub fn get(&self, url: &str) -> RequestBuilder {
        self.client.get(url)
    }

    pub fn post(&self, url: &str) -> RequestBuilder {
        self.client.post(url)
    }

    /// Like `text`, but keeps the response in `pages` so it can be stored as received.
    pub async fn record<'a>(
        &self,
        request: RequestBuilder,
        pages: &'a mut Vec<Page>,
    ) -> Result<&'a str> {
        let url = request
            .try_clone()
            .and_then(|r| r.build().ok())
            .map(|r| r.url().to_string())
            .unwrap_or_default();
        let body = self.text(request).await?;
        pages.push(Page { url, body });
        Ok(&pages.last().expect("just pushed").body)
    }

    /// Sends with retries on 429 and 5xx, returning the body of a 2xx response.
    pub async fn text(&self, request: RequestBuilder) -> Result<String> {
        Ok(self.send(request).await?.text().await?)
    }

    /// Like `text`, for binary bodies such as archives.
    pub async fn bytes(&self, request: RequestBuilder) -> Result<Vec<u8>> {
        Ok(self.send(request).await?.bytes().await?.to_vec())
    }

    async fn send(&self, request: RequestBuilder) -> Result<reqwest::Response> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let req = request.try_clone().expect("streaming bodies are not used");
            let resp = req.send().await?;
            let status = resp.status();
            let url = resp.url().to_string();
            if status.is_success() {
                return Ok(resp);
            }
            let retryable = status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error();
            if !retryable || attempt >= MAX_ATTEMPTS {
                return Err(if status == StatusCode::TOO_MANY_REQUESTS {
                    SourceError::RateLimited(url)
                } else {
                    SourceError::Status { status, url }
                });
            }
            let wait = retry_after(&resp).unwrap_or(Duration::from_secs(5 * 2u64.pow(attempt - 1)));
            tracing::warn!(%url, %status, ?wait, "retrying");
            sleep(wait).await;
        }
    }
}

fn retry_after(resp: &reqwest::Response) -> Option<Duration> {
    let secs = resp
        .headers()
        .get(header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .parse()
        .ok()?;
    Some(Duration::from_secs(secs).min(Duration::from_secs(60)))
}

/// Enforces a minimum interval between requests to one API.
pub struct Pacer {
    interval: Duration,
    next: Mutex<Instant>,
}

impl Pacer {
    pub fn new(interval: Duration) -> Self {
        Pacer {
            interval,
            next: Mutex::new(Instant::now()),
        }
    }

    pub async fn wait(&self) {
        let mut next = self.next.lock().await;
        sleep_until(*next).await;
        *next = Instant::now() + self.interval;
    }
}

#[cfg(test)]
pub fn test_http() -> Http {
    let ua = std::env::var("DRAGONFLY_USER_AGENT").expect("live tests need DRAGONFLY_USER_AGENT");
    Http::new(&ua).unwrap()
}
