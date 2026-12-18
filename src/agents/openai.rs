//! OpenAI Responses API with strict JSON-schema output, in one call or several with tools.
//! No streaming.

use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::time::Duration;

const OPENAI_BASE: &str = "https://api.openai.com/v1";

/// A hand-written output schema in OpenAI's strict subset: every object lists all its
/// properties as required and sets `additionalProperties: false`.
pub struct Schema {
    pub name: &'static str,
    pub schema: Value,
}

pub struct Request<'a> {
    pub model: &'a str,
    /// Trusted instructions, sent as the system message.
    pub instructions: &'a str,
    /// Untrusted data for the model to work on, sent as the user message.
    pub input: String,
    pub schema: &'a Schema,
    pub max_output_tokens: u32,
}

#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    #[error("request failed: {0}")]
    Request(#[from] reqwest::Error),
    #[error("HTTP {status}: {body}")]
    Status {
        status: reqwest::StatusCode,
        body: String,
    },
    #[error("model refused: {0}")]
    Refusal(String),
    #[error("incomplete response: {0}")]
    Incomplete(String),
    #[error("unexpected response: {0}")]
    Parse(String),
    /// Caught before sending, so it costs nothing.
    #[error("schema not valid in strict mode: {0}")]
    Schema(String),
}

const MAX_ATTEMPTS: u32 = 4;
const MAX_WAIT: Duration = Duration::from_secs(60);

const OUT_OF_CREDIT: &[&str] = &["insufficient_quota", "credit_balance_exhausted"];

impl ModelError {
    /// No credit, bad key or no access: every further call fails the same way.
    pub fn stops_run(&self) -> bool {
        match self {
            ModelError::Status { status, body } => {
                matches!(status.as_u16(), 401 | 403)
                    || (matches!(status.as_u16(), 400 | 404)
                        && serde_json::from_str::<Value>(body).is_ok_and(|v| {
                            v["error"]["param"] == "model"
                                || v["error"]["code"] == "model_not_found"
                        }))
                    || OUT_OF_CREDIT.iter().any(|c| body.contains(c))
            }
            ModelError::Schema(_) => true,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u32,
    pub output_tokens: u32,
}

/// One call, kept whole for the `model_call` log whether or not it succeeded.
pub struct Call<T> {
    pub started_at: DateTime<Utc>,
    pub model: String,
    pub request: Value,
    pub response: Option<Value>,
    pub usage: Usage,
    pub result: Result<T, ModelError>,
}

pub struct OpenAi {
    client: reqwest::Client,
    url: String,
    api_key: Option<String>,
}

impl OpenAi {
    /// OpenAI with OPENAI_API_KEY, or any server speaking the same API (a local Ollama)
    /// at DRAGONFLY_LLM_URL, where the key is optional.
    pub fn from_env() -> anyhow::Result<OpenAi> {
        let base = std::env::var("DRAGONFLY_LLM_URL").ok();
        let api_key = std::env::var("OPENAI_API_KEY").ok();
        if base.is_none() && api_key.is_none() {
            anyhow::bail!("set OPENAI_API_KEY, or DRAGONFLY_LLM_URL for a local model server");
        }
        let local = base.is_some();
        let base = base.unwrap_or_else(|| OPENAI_BASE.into());
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(if local { 900 } else { 300 }))
            .build()?;
        Ok(OpenAi {
            client,
            url: format!("{}/responses", base.trim_end_matches('/')),
            api_key: if local { None } else { api_key },
        })
    }

    pub async fn structured<T: DeserializeOwned>(&self, request: &Request<'_>) -> Call<T> {
        self.call(request_body(request), output).await
    }

    /// One conversation turn, which can return tool calls instead of final output.
    pub async fn respond(&self, body: Value) -> Call<Value> {
        self.call(body, |v| failure(v).map_or_else(|| Ok(v.clone()), Err))
            .await
    }

    async fn call<T>(&self, request: Value, parse: fn(&Value) -> Result<T, ModelError>) -> Call<T> {
        let started_at = Utc::now();
        let mut response = None;
        let result = async {
            let violations = strict_violations(&request["text"]["format"]["schema"]);
            if !violations.is_empty() {
                return Err(ModelError::Schema(violations.join("; ")));
            }
            let (status, text) = self.send(&request).await?;
            response = serde_json::from_str::<Value>(&text).ok();
            if !status.is_success() {
                return Err(ModelError::Status {
                    status,
                    body: text.chars().take(2000).collect(),
                });
            }
            let json = response
                .as_ref()
                .ok_or_else(|| ModelError::Parse("response body is not JSON".into()))?;
            parse(json)
        }
        .await;
        let model = response
            .as_ref()
            .and_then(|v| v["model"].as_str())
            .or_else(|| request["model"].as_str())
            .unwrap_or_default()
            .to_owned();
        let usage = response.as_ref().map(usage).unwrap_or_default();
        Call {
            started_at,
            model,
            request,
            response,
            usage,
            result,
        }
    }

    /// Posts a body, retrying rate limits and server errors with growing waits.
    async fn send(&self, body: &Value) -> Result<(reqwest::StatusCode, String), reqwest::Error> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let mut post = self.client.post(&self.url).json(body);
            if let Some(key) = &self.api_key {
                post = post.bearer_auth(key);
            }
            let resp = post.send().await?;
            let status = resp.status();
            let asked = resp
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok()?.parse().ok())
                .map(Duration::from_secs);
            let text = resp.text().await?;
            // An exhausted quota also answers 429 but won't recover in seconds.
            let quota = OUT_OF_CREDIT.iter().any(|c| text.contains(c));
            let retryable = (status.as_u16() == 429 && !quota) || status.is_server_error();
            if retryable && attempt < MAX_ATTEMPTS {
                let wait = asked
                    .unwrap_or(Duration::from_secs(5 * 2u64.pow(attempt - 1)))
                    .min(MAX_WAIT);
                tracing::warn!(%status, ?wait, "openai request failed, retrying");
                tokio::time::sleep(wait).await;
                continue;
            }
            return Ok((status, text));
        }
    }
}

/// The JSON body sent to `POST /v1/responses`.
pub fn request_body(request: &Request<'_>) -> Value {
    json!({
        "model": request.model,
        "input": [
            {"role": "system", "content": request.instructions},
            {"role": "user", "content": request.input},
        ],
        "text": {"format": {
            "type": "json_schema",
            "name": request.schema.name,
            "schema": request.schema.schema,
            "strict": true,
        }},
        "max_output_tokens": request.max_output_tokens,
        "store": false,
    })
}

fn usage(body: &Value) -> Usage {
    let tokens = |k: &str| {
        body.pointer(&format!("/usage/{k}"))
            .and_then(Value::as_u64)
            .map_or(0, |n| n.min(u32::MAX as u64) as u32)
    };
    Usage {
        input_tokens: tokens("input_tokens"),
        output_tokens: tokens("output_tokens"),
    }
}

/// An incomplete or failed response, as an error.
fn failure(body: &Value) -> Option<ModelError> {
    let status = body.get("status").and_then(Value::as_str);
    if status == Some("incomplete") {
        let reason = body
            .pointer("/incomplete_details/reason")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        return Some(ModelError::Incomplete(reason.to_string()));
    }
    let error = body.get("error").filter(|e| !e.is_null());
    if status == Some("failed") || error.is_some() {
        let msg = error
            .and_then(|e| e.get("message").and_then(Value::as_str))
            .map(str::to_string)
            .or_else(|| error.map(Value::to_string))
            .unwrap_or_else(|| "response failed".into());
        return Some(ModelError::Parse(msg));
    }
    None
}

pub fn output<T: DeserializeOwned>(body: &Value) -> Result<T, ModelError> {
    if let Some(e) = failure(body) {
        return Err(e);
    }

    let parts = body
        .get("output")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|i| i.get("type").and_then(Value::as_str) == Some("message"))
        .filter_map(|i| i.get("content").and_then(Value::as_array))
        .flatten();
    let mut text = None;
    for part in parts {
        match part.get("type").and_then(Value::as_str) {
            Some("refusal") => {
                let r = part.get("refusal").and_then(Value::as_str).unwrap_or("");
                return Err(ModelError::Refusal(r.to_string()));
            }
            Some("output_text") if text.is_none() => {
                text = part.get("text").and_then(Value::as_str);
            }
            _ => {}
        }
    }
    let text = text.ok_or_else(|| ModelError::Parse("no output_text in response".into()))?;
    serde_json::from_str(text)
        .map_err(|e| ModelError::Parse(format!("output does not match schema: {e}")))
}

const UNSUPPORTED: &[&str] = &[
    "minLength",
    "maxLength",
    "pattern",
    "format",
    "minimum",
    "maximum",
    "minItems",
    "maxItems",
    "uniqueItems",
    "patternProperties",
    "default",
];

/// Problems that would make OpenAI reject `schema` in strict mode. Empty when valid.
pub fn strict_violations(schema: &Value) -> Vec<String> {
    let mut out = Vec::new();
    walk(schema, "$", &mut out);
    out
}

fn walk(node: &Value, path: &str, out: &mut Vec<String>) {
    let Some(obj) = node.as_object() else { return };
    for k in UNSUPPORTED {
        if obj.contains_key(*k) {
            out.push(format!("{path}: unsupported keyword {k}"));
        }
    }
    let props = obj.get("properties").and_then(Value::as_object);
    let is_object = obj.get("type").and_then(Value::as_str) == Some("object") || props.is_some();
    if is_object {
        if obj.get("additionalProperties") != Some(&Value::Bool(false)) {
            out.push(format!("{path}: missing additionalProperties false"));
        }
        let mut keys: Vec<&str> = props
            .into_iter()
            .flat_map(|p| p.keys().map(String::as_str))
            .collect();
        let mut required: Vec<&str> = obj
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        keys.sort_unstable();
        required.sort_unstable();
        if keys != required {
            out.push(format!("{path}: required must list exactly all properties"));
        }
    }
    if let Some(props) = props {
        for (k, v) in props {
            walk(v, &format!("{path}.properties.{k}"), out);
        }
    }
    if let Some(items) = obj.get("items") {
        walk(items, &format!("{path}.items"), out);
    }
    if let Some(any) = obj.get("anyOf").and_then(Value::as_array) {
        for (i, v) in any.iter().enumerate() {
            walk(v, &format!("{path}.anyOf[{i}]"), out);
        }
    }
    if let Some(defs) = obj.get("$defs").and_then(Value::as_object) {
        for (k, v) in defs {
            walk(v, &format!("{path}.$defs.{k}"), out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Deserialize, PartialEq)]
    struct Out {
        picks: Vec<u32>,
    }

    fn parse_response<T: DeserializeOwned>(body: &Value) -> (Usage, Result<T, ModelError>) {
        (usage(body), output(body))
    }

    fn fixture(s: &str) -> Value {
        serde_json::from_str(s).unwrap()
    }

    #[test]
    fn completed_with_reasoning_item() {
        let body = fixture(include_str!("fixtures/openai_completed.json"));
        let (usage, r) = parse_response::<Out>(&body);
        assert_eq!(
            usage,
            Usage {
                input_tokens: 120,
                output_tokens: 45
            }
        );
        assert_eq!(r.unwrap(), Out { picks: vec![1, 2] });
    }

    #[test]
    fn refusal() {
        let body = fixture(include_str!("fixtures/openai_refusal.json"));
        let (usage, r) = parse_response::<Out>(&body);
        assert_eq!(usage.input_tokens, 80);
        assert!(matches!(r, Err(ModelError::Refusal(m)) if m.contains("can't help")));
    }

    #[test]
    fn incomplete() {
        let body = fixture(include_str!("fixtures/openai_incomplete.json"));
        let (usage, r) = parse_response::<Out>(&body);
        assert_eq!(usage.output_tokens, 100);
        assert!(matches!(r, Err(ModelError::Incomplete(m)) if m == "max_output_tokens"));
    }

    #[test]
    fn mismatched_output() {
        let body = fixture(include_str!("fixtures/openai_mismatch.json"));
        let (_, r) = parse_response::<Out>(&body);
        assert!(matches!(r, Err(ModelError::Parse(_))));
    }

    #[test]
    fn failed_and_empty() {
        let failed = json!({"status": "failed", "error": {"message": "boom"}, "output": []});
        assert!(
            matches!(parse_response::<Out>(&failed).1, Err(ModelError::Parse(m)) if m == "boom")
        );
        let empty = json!({"status": "completed", "output": [{"type": "reasoning"}]});
        assert!(matches!(
            parse_response::<Out>(&empty).1,
            Err(ModelError::Parse(_))
        ));
    }

    #[test]
    fn credit_and_auth_errors_stop_a_run() {
        let status = |code: u16, body: &str| ModelError::Status {
            status: reqwest::StatusCode::from_u16(code).unwrap(),
            body: body.into(),
        };
        assert!(status(429, r#"{"error":{"code":"credit_balance_exhausted"}}"#).stops_run());
        assert!(status(401, "invalid api key").stops_run());
        assert!(!status(429, "rate limit").stops_run());
        assert!(!status(500, "oops").stops_run());
        let bad_model = "{\n  \"error\": {\n    \"message\": \"Invalid model ID.\",\n    \"param\": \"model\"\n  }\n}";
        assert!(status(400, bad_model).stops_run());
        assert!(status(400, r#"{"error":{"param":"model"}}"#).stops_run());
        assert!(status(404, r#"{"error":{"code":"model_not_found"}}"#).stops_run());
        assert!(!status(400, r#"{"error":{"param":"input"}}"#).stops_run());
    }

    #[test]
    fn body_shape() {
        let schema = Schema {
            name: "picks",
            schema: json!({"type": "object"}),
        };
        let req = Request {
            model: "gpt-x",
            instructions: "do it",
            input: "data".into(),
            schema: &schema,
            max_output_tokens: 500,
        };
        let b = request_body(&req);
        assert_eq!(b["model"], "gpt-x");
        assert_eq!(b["input"][0], json!({"role": "system", "content": "do it"}));
        assert_eq!(b["input"][1], json!({"role": "user", "content": "data"}));
        assert_eq!(b["text"]["format"]["name"], "picks");
        assert_eq!(b["text"]["format"]["strict"], true);
        assert_eq!(b["text"]["format"]["type"], "json_schema");
        assert_eq!(b["store"], false);
        assert_eq!(b["max_output_tokens"], 500);
    }

    #[test]
    fn strict_valid() {
        let s = json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["picks", "note"],
            "properties": {
                "note": {"anyOf": [{"type": "string"}, {"type": "null"}]},
                "picks": {"type": "array", "items": {"$ref": "#/$defs/pick"}}
            },
            "$defs": {"pick": {
                "type": "object", "additionalProperties": false,
                "required": ["id"], "properties": {"id": {"type": "integer"}}
            }}
        });
        assert_eq!(strict_violations(&s), Vec::<String>::new());
    }

    #[test]
    fn strict_invalid() {
        let s = json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["picks"],
            "properties": {
                "picks": {"type": "array", "maxItems": 3, "items": {
                    "type": "object",
                    "required": ["id"],
                    "properties": {"id": {"type": "string", "minLength": 1}, "x": {"type": "integer"}}
                }},
                "alt": {"anyOf": [{"type": "string", "pattern": "a"}]}
            },
            "$defs": {"d": {"type": "object", "properties": {}, "additionalProperties": false, "required": [], "default": {}}}
        });
        let v = strict_violations(&s);
        let has = |needle: &str| v.iter().any(|m| m.contains(needle));
        assert!(
            has("$.properties.picks.items: missing additionalProperties false"),
            "{v:?}"
        );
        assert!(has("$.properties.picks.items: required must list"), "{v:?}");
        assert!(
            has("$.properties.picks: unsupported keyword maxItems"),
            "{v:?}"
        );
        assert!(
            has("$.properties.picks.items.properties.id: unsupported keyword minLength"),
            "{v:?}"
        );
        assert!(
            has("$.properties.alt.anyOf[0]: unsupported keyword pattern"),
            "{v:?}"
        );
        assert!(has("$.$defs.d: unsupported keyword default"), "{v:?}");
        assert!(has("$: required must list"), "{v:?}");
    }
}
