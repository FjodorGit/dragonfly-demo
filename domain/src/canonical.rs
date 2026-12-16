use url::Url;

const EXEMPT_HOSTS: &[&str] = &["sec.gov", "news.google.com"];

const TRACKING_KEYS: &[&str] = &[
    "fbclid",
    "gclid",
    "dclid",
    "msclkid",
    "mc_cid",
    "mc_eid",
    "ref",
    "ref_src",
    "ref_url",
    "referrer",
    "cmpid",
    "cmp",
    "ocid",
    "smid",
    "smtyp",
    "guccounter",
    "guce_referrer",
    "guce_referrer_sig",
    "_ga",
    "_gl",
    "igshid",
    "s_cid",
    "share",
    "taid",
    "xtor",
    "ito",
    "at_medium",
    "at_campaign",
    "sr_share",
    "amp",
];

/// Canonical form of a URL, used as the identity of a lead. Not for fetching.
pub fn canonical(url: &Url) -> Url {
    if !matches!(url.scheme(), "http" | "https") {
        return url.clone();
    }
    let mut out = url.clone();
    let _ = out.set_scheme("https");
    if out.port() == Some(443) {
        let _ = out.set_port(None);
    }
    let _ = out.set_username("");
    let _ = out.set_password(None);
    out.set_fragment(None);

    let host = out.host_str().map(normalize_host);
    if let Some(host) = &host {
        let _ = out.set_host(Some(host));
    }
    if host.as_deref().is_some_and(|h| EXEMPT_HOSTS.contains(&h)) {
        return out;
    }

    let path = canonical_path(out.path());
    out.set_path(&path);
    let query = canonical_query(out.query());
    out.set_query(query.as_deref());
    out
}

fn normalize_host(host: &str) -> String {
    let host = host.to_ascii_lowercase();
    for prefix in ["www.", "amp."] {
        if let Some(rest) = host.strip_prefix(prefix)
            && !rest.is_empty()
        {
            return rest.to_owned();
        }
    }
    host
}

fn canonical_path(path: &str) -> String {
    let mut segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    while let Some(last) = segments.last() {
        let is_index = ["index.html", "index.htm", "index.php"]
            .iter()
            .any(|i| last.eq_ignore_ascii_case(i));
        let is_amp = segments.len() > 1 && last.eq_ignore_ascii_case("amp");
        if is_index || is_amp {
            segments.pop();
        } else {
            break;
        }
    }
    format!("/{}", segments.join("/"))
}

fn canonical_query(query: Option<&str>) -> Option<String> {
    let mut pairs: Vec<(&str, &str)> = query?
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| p.split_once('=').unwrap_or((p, "")))
        .filter(|(k, v)| !is_tracking(k, v))
        .collect();
    if pairs.is_empty() {
        return None;
    }
    pairs.sort();
    let joined: Vec<String> = pairs
        .iter()
        .map(|(k, v)| {
            if v.is_empty() {
                (*k).to_owned()
            } else {
                format!("{k}={v}")
            }
        })
        .collect();
    Some(joined.join("&"))
}

fn is_tracking(key: &str, value: &str) -> bool {
    let key = key.to_ascii_lowercase();
    let value = value.to_ascii_lowercase();
    key.starts_with("utm_")
        || TRACKING_KEYS.contains(&key.as_str())
        || (key == "source" && matches!(value.as_str(), "rss" | "twitter" | "feed"))
        || (key == "outputtype" && value == "amp")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(s: &str) -> String {
        canonical(&Url::parse(s).unwrap()).to_string()
    }

    const INPUTS: &[&str] = &[
        "http://WWW.Example.com:80/a//b/",
        "https://example.com/",
        "https://example.com",
        "https://example.com/a?utm_source=x&id=5&page=2#frag",
        "https://user:pw@example.com:443/a/index.html",
        "https://amp.theguardian.com/x",
        "https://example.com/story/amp/",
        "https://example.com/story?outputType=amp",
        "https://example.com/amp",
        "https://example.com/a/amp/index.html",
        "https://example.com/A/B?b=2&a=1&a=0",
        "https://example.com/a?fbclid=1&gclid=2",
        "https://www.sec.gov/Archives/edgar/data/1/ABC//x/?b=1&a=2#f",
        "https://news.google.com/rss/articles/CBMi?oc=5&hl=en",
        "ftp://Example.com/a//b/",
        "mailto:a@b.com",
        "http://example.com:8080/a/",
        "http://example.com:443/a",
        "https://example.com/a?flag&x=",
    ];

    #[test]
    fn idempotent() {
        for s in INPUTS {
            let once = canonical(&Url::parse(s).unwrap());
            assert_eq!(canonical(&once), once, "{s}");
        }
    }

    #[test]
    fn spec_example() {
        assert_eq!(
            c("http://WWW.Example.com:80/a//b/"),
            "https://example.com/a/b"
        );
    }

    #[test]
    fn scheme() {
        assert_eq!(c("http://example.com/a"), "https://example.com/a");
        assert_eq!(c("ftp://Example.com/a//b/"), "ftp://example.com/a//b/");
        assert_eq!(c("mailto:a@b.com"), "mailto:a@b.com");
    }

    #[test]
    fn host_port_userinfo_fragment() {
        assert_eq!(c("https://WWW.Example.COM/a"), "https://example.com/a");
        assert_eq!(c("https://amp.example.com/a"), "https://example.com/a");
        assert_eq!(c("https://m.example.com/a"), "https://m.example.com/a");
        assert_eq!(
            c("https://www2.example.com/a"),
            "https://www2.example.com/a"
        );
        assert_eq!(c("https://example.com:443/a"), "https://example.com/a");
        assert_eq!(c("http://example.com:443/a"), "https://example.com/a");
        assert_eq!(c("http://example.com:8080/a"), "https://example.com:8080/a");
        assert_eq!(c("https://u:p@example.com/a"), "https://example.com/a");
        assert_eq!(c("https://example.com/a#top"), "https://example.com/a");
    }

    #[test]
    fn tracking_params_dropped() {
        assert_eq!(
            c(
                "https://example.com/a?UTM_Source=x&utm_medium=y&fbclid=1&GCLID=2&_ga=3&xtor=4&share=1"
            ),
            "https://example.com/a"
        );
        assert_eq!(
            c("https://example.com/a?utm_source=x"),
            "https://example.com/a"
        );
        assert_eq!(
            c("https://example.com/a?ref=x&ref_src=y&referrer=z&cmp=1&ito=2"),
            "https://example.com/a"
        );
    }

    #[test]
    fn source_param_conditional() {
        assert_eq!(
            c("https://example.com/a?source=rss"),
            "https://example.com/a"
        );
        assert_eq!(
            c("https://example.com/a?source=Twitter"),
            "https://example.com/a"
        );
        assert_eq!(
            c("https://example.com/a?source=feed"),
            "https://example.com/a"
        );
        assert_eq!(
            c("https://example.com/a?source=nyt"),
            "https://example.com/a?source=nyt"
        );
    }

    #[test]
    fn meaningful_params_kept_and_sorted() {
        assert_eq!(
            c("https://example.com/a?page=2&id=5"),
            "https://example.com/a?id=5&page=2"
        );
        assert_eq!(
            c("https://example.com/a?id=5&utm_source=x&page=2"),
            "https://example.com/a?id=5&page=2"
        );
        assert_eq!(
            c("https://example.com/a?a=2&a=1"),
            "https://example.com/a?a=1&a=2"
        );
    }

    #[test]
    fn path_rules() {
        assert_eq!(c("https://example.com//a///b//"), "https://example.com/a/b");
        assert_eq!(c("https://example.com/"), "https://example.com/");
        assert_eq!(c("https://example.com"), "https://example.com/");
        assert_eq!(
            c("https://example.com/a/index.html"),
            "https://example.com/a"
        );
        assert_eq!(
            c("https://example.com/a/index.htm"),
            "https://example.com/a"
        );
        assert_eq!(
            c("https://example.com/a/index.php"),
            "https://example.com/a"
        );
        assert_eq!(c("https://example.com/index.html"), "https://example.com/");
        assert_eq!(c("https://example.com/a%20b/"), "https://example.com/a%20b");
    }

    #[test]
    fn path_case_preserved() {
        assert_eq!(
            c("https://example.com/Foo/BAR"),
            "https://example.com/Foo/BAR"
        );
    }

    #[test]
    fn amp_forms() {
        assert_eq!(
            c("https://amp.theguardian.com/x"),
            "https://theguardian.com/x"
        );
        assert_eq!(
            c("https://example.com/story/amp/"),
            "https://example.com/story"
        );
        assert_eq!(
            c("https://example.com/story/amp"),
            "https://example.com/story"
        );
        assert_eq!(
            c("https://example.com/story?outputType=amp"),
            "https://example.com/story"
        );
        assert_eq!(
            c("https://example.com/story?outputType=other"),
            "https://example.com/story?outputType=other"
        );
        assert_eq!(
            c("https://example.com/story?amp=1"),
            "https://example.com/story"
        );
    }

    #[test]
    fn exempt_hosts() {
        assert_eq!(
            c("http://WWW.SEC.gov:80/Archives/edgar/data/1/AbC//x/?b=1&a=2&utm_source=x#f"),
            "https://sec.gov/Archives/edgar/data/1/AbC//x/?b=1&a=2&utm_source=x"
        );
        assert_eq!(
            c("http://news.google.com/rss/articles/CBMiXyZ/?oc=5&hl=en&utm_source=x"),
            "https://news.google.com/rss/articles/CBMiXyZ/?oc=5&hl=en&utm_source=x"
        );
    }
}
