//! Bounded, authenticated reads of the keeper event feed.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;
use std::{collections::BTreeMap, io::Read};

mod brief_stats;
pub use brief_stats::brief_stats;

pub(crate) enum JsonInputError {
    Read,
    TooLarge,
    InvalidJson,
}

/// Decode one JSON document within the caller's byte budget.
pub(crate) fn bounded_json<T: serde::de::DeserializeOwned>(
    reader: impl Read,
    limit: u64,
) -> Result<T, JsonInputError> {
    let mut bytes = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| JsonInputError::Read)?;
    if bytes.len() as u64 > limit {
        return Err(JsonInputError::TooLarge);
    }
    serde_json::from_slice(&bytes).map_err(|_| JsonInputError::InvalidJson)
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Page {
    pub rows: Vec<Value>,
    pub next_cursor: u64,
    pub more: bool,
}

/// The limit of a keeper read that asks for no shorter one.
pub(crate) const CLIENT_LIMIT: Duration = Duration::from_secs(20);

pub(crate) struct Client {
    url: String,
    token: String,
    agent: ureq::Agent,
}

impl Client {
    pub(crate) fn new(env: &BTreeMap<String, String>) -> Result<Self, String> {
        Self::with_token_file(env, "PG_TOKEN_FILE")
    }

    pub(crate) fn with_token_file(
        env: &BTreeMap<String, String>,
        key: &str,
    ) -> Result<Self, String> {
        let url = env.get("PG_URL").ok_or("PG_URL required")?;
        let token_file = env.get(key).ok_or_else(|| format!("{key} required"))?;
        let token =
            std::fs::read_to_string(token_file).map_err(|_| "cannot read keeper token file")?;
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(CLIENT_LIMIT))
            .build()
            .into();
        Ok(Self {
            url: url.trim_end_matches('/').into(),
            token,
            agent,
        })
    }

    pub(crate) fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, String> {
        self.get_within(path, CLIENT_LIMIT)
    }

    /// Send an authenticated JSON request to a Keeper write verb.
    pub(crate) fn post<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        body: &impl Serialize,
    ) -> Result<T, String> {
        let mut response = self
            .agent
            .post(format!("{}/{path}", self.url))
            .header("Authorization", format!("Bearer {}", self.token.trim()))
            .config()
            .http_status_as_error(false)
            .build()
            .send_json(body)
            .map_err(request_error)?;
        let status = response.status();
        if !status.is_success() {
            let details = response.body_mut().read_json::<Value>().ok();
            let reason = details
                .as_ref()
                .and_then(|json| json["msg"].as_str())
                .unwrap_or("request refused");
            return Err(format!(
                "Keeper returned HTTP {}: {reason}",
                status.as_u16()
            ));
        }
        response
            .body_mut()
            .read_json()
            .map_err(|_| "invalid keeper response".into())
    }

    /// Read with a shorter limit than the client's own.
    pub(crate) fn get_within<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        limit: Duration,
    ) -> Result<T, String> {
        self.request(path)
            .config()
            .timeout_global(Some(limit))
            .build()
            .call()
            .map_err(request_error)?
            .body_mut()
            .read_json()
            .map_err(|_| "invalid keeper response".into())
    }

    /// Read a larger projection with an explicit byte budget and a distinct size refusal.
    pub(crate) fn get_bounded<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        limit: u64,
    ) -> Result<T, String> {
        let mut response = self
            .request(path)
            .config()
            .http_status_as_error(false)
            .build()
            .call()
            .map_err(request_error)?;
        let status = response.status().as_u16();
        let reader = response.body_mut().with_config().limit(u64::MAX).reader();
        if !(200..300).contains(&status) {
            let message: Option<Value> = bounded_json(reader, limit).ok();
            return Err(
                match message.as_ref().and_then(|body| body["msg"].as_str()) {
                    Some(reason) => format!("keeper returned HTTP {status}: {reason}"),
                    None => format!("keeper returned HTTP {status}"),
                },
            );
        }
        bounded_json(reader, limit).map_err(|error| match error {
            JsonInputError::Read => "cannot read keeper response".into(),
            JsonInputError::TooLarge => {
                format!("keeper response exceeds the {limit} byte limit; move since later")
            }
            JsonInputError::InvalidJson => "invalid keeper response".into(),
        })
    }

    fn request(&self, path: &str) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
        self.agent
            .get(format!("{}/{path}", self.url))
            .header("Authorization", format!("Bearer {}", self.token.trim()))
    }

    pub(crate) fn events(&self, since: u64, limit: u16) -> Result<Page, String> {
        self.get(&format!("v1/events?since={since}&limit={limit}"))
    }
}

fn request_error(error: ureq::Error) -> String {
    match error {
        ureq::Error::StatusCode(status) => format!("keeper returned HTTP {status}"),
        _ => "keeper request failed".into(),
    }
}

pub fn cli(env: &BTreeMap<String, String>, args: &[String]) -> Result<Page, String> {
    let mut since = None;
    let mut limit = None;
    for pair in args.chunks(2) {
        match pair {
            [flag, value] if flag == "--since" && since.is_none() => {
                since = Some(value.parse().map_err(|_| "invalid events cursor")?);
            }
            [flag, value] if flag == "--limit" && limit.is_none() => {
                limit = Some(value.parse().map_err(|_| "invalid events limit")?);
            }
            _ => return Err("usage: plangraph keeper events [--since SEQ] [--limit N]".into()),
        }
    }
    Client::new(env)?.events(since.unwrap_or(0), limit.unwrap_or(100))
}
