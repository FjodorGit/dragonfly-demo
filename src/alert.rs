//! Tells the operator how a scheduled run went, by pinging a healthchecks.io-style URL
//! (`DRAGONFLY_PING_URL`): `/start` when it begins, the URL itself on success, `/fail` with the
//! failed steps. The service alerts on a failure and on a run that never comes. The reader of
//! the primer sees none of this.

use std::time::Duration;

pub struct Ping {
    http: reqwest::Client,
    url: Option<String>,
}

impl Ping {
    pub fn from_env() -> Ping {
        let url = std::env::var("DRAGONFLY_PING_URL")
            .ok()
            .map(|u| u.trim_end_matches('/').to_string())
            .filter(|u| !u.is_empty());
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_default();
        Ping { http, url }
    }

    pub async fn start(&self) {
        self.send("/start", String::new()).await;
    }

    pub async fn finish(&self, result: &anyhow::Result<()>) {
        match result {
            Ok(()) => self.send("", "ok".into()).await,
            Err(e) => self.send("/fail", format!("{e:#}")).await,
        }
    }

    /// A ping that fails is reported and never fails the run.
    async fn send(&self, path: &str, body: String) {
        let Some(url) = &self.url else { return };
        let sent = self
            .http
            .post(format!("{url}{path}"))
            .body(body)
            .send()
            .await;
        if let Err(e) = sent.and_then(|r| r.error_for_status()) {
            eprintln!("ping {path}: {e}");
        }
    }
}
