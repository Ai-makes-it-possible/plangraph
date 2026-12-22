//! Omnigraph 0.13 HTTP boundary; no retries or redirect following.
//! Companion publication uses a conditional receipt-state follow-up.
use crate::{credentials::read_token, io::Error, writer_privacy::WriterPrivacy};
use serde::Serialize;
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    io::Read,
    path::Path,
    time::Duration,
};

#[path = "http_publish.rs"]
mod publish;
#[path = "http_recall.rs"]
pub(crate) mod recall;

/// Approved V1 capabilities shared by the binary and HTTP reconstruction.
pub fn capabilities() -> crate::Capabilities {
    recall::capabilities()
}

pub struct Http {
    agent: ureq::Agent,
    base: String,
    token: String,
    writer: Option<WriterPrivacy>,
    contract_mismatch: Cell<bool>,
    /// HTTP status or transport error of the latest failed graph request.
    failure: RefCell<Option<String>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum AccessError {
    HealthUnavailable,
    HealthTimeout,
    WrongGraph,
    MissingHub,
    Unauthorized,
    Forbidden,
    UnsupportedApi,
    ReadUnavailable,
    ReadTimeout,
}

#[derive(Serialize)]
pub struct Request<'a, P: Serialize> {
    pub query: &'a str,
    pub params: P,
}

#[derive(Serialize)]
struct PinnedRequest<'a> {
    query: &'a str,
    params: Value,
    snapshot: &'a str,
}

impl Http {
    fn post_snapshot(&self, query: &str, project: &str, snapshot: &str) -> Result<Value, Error> {
        self.post(
            "query",
            &PinnedRequest {
                query,
                params: serde_json::json!({"project": project}),
                snapshot,
            },
            None,
        )
    }
    /// `base` includes the graph route. Only TLS or loopback HTTP is accepted.
    pub fn new(base: &str, token_file: &Path, timeout: Duration) -> Result<Self, Error> {
        if !valid_base(base) || timeout.is_zero() {
            return Err(Error::Outage);
        }
        Ok(Self {
            agent: ureq::Agent::config_builder()
                // ureq 3.5.1 defaults to Proxy::try_from_env(); never forward credentials.
                .proxy(None)
                .max_redirects(0)
                .timeout_global(Some(timeout))
                .build()
                .into(),
            base: base.trim_end_matches('/').into(),
            token: read_token(token_file)?,
            writer: None,
            contract_mismatch: Cell::new(false),
            failure: RefCell::new(None),
        })
    }

    /// Check the canonical writer graph before a writer credential is opened.
    pub fn is_writer_graph(base: &str) -> bool {
        base.trim_end_matches('/')
            .parse::<ureq::http::Uri>()
            .is_ok_and(|uri| uri.path() == "/graphs/plangraph-writers")
    }

    /// Open a writer-scoped transport and apply privacy checks to reads and writes.
    pub fn new_writer(
        base: &str,
        token_file: &Path,
        private_terms: &Path,
        timeout: Duration,
    ) -> Result<Self, Error> {
        if !Self::is_writer_graph(base) {
            return Err(Error::InvalidScope);
        }
        let writer = WriterPrivacy::load(private_terms)?;
        let mut http = Self::new(base, token_file, timeout)?;
        http.writer = Some(writer);
        Ok(http)
    }

    /// The host copy is scoped to the central plangraph graph.
    pub fn is_plangraph(&self) -> bool {
        plangraph_graph(&self.base)
    }

    /// Validate the same canonicalized graph URL the snapshot transport will use.
    pub(crate) fn snapshot_base(base: &str) -> bool {
        valid_base(base) && plangraph_graph(base.trim_end_matches('/'))
    }

    /// Open the read-only 0.13 baseline stream for the central graph.
    pub fn graph_baseline(&self) -> Result<impl Read, Error> {
        if !self.is_plangraph() {
            return Err(Error::InvalidScope);
        }
        let response = self
            .send("changes/baseline", b"{}", None)
            .map_err(read_error)?;
        if !response.status().is_success() {
            return Err(Error::Unavailable);
        }
        Ok(response.into_body().into_reader())
    }

    pub fn query<P: Serialize>(&self, request: &Request<'_, P>) -> Result<Value, Error> {
        self.post("query", request, None)
    }

    /// Whether a graph response specifically reported a contract mismatch.
    pub fn contract_mismatch(&self) -> bool {
        self.contract_mismatch.get()
    }

    /// Run the unauthenticated service health check on the configured origin.
    pub fn check_health(&self) -> Result<(), AccessError> {
        let uri: ureq::http::Uri = self
            .base
            .parse()
            .map_err(|_| AccessError::HealthUnavailable)?;
        let health = format!(
            "{}://{}/healthz",
            uri.scheme_str().ok_or(AccessError::HealthUnavailable)?,
            uri.authority().ok_or(AccessError::HealthUnavailable)?
        );
        match self
            .agent
            .get(health)
            .config()
            .http_status_as_error(false)
            .build()
            .call()
        {
            Ok(response) if response.status() == 200 => Ok(()),
            Ok(mut response) => {
                self.observe_contract(&mut response);
                Err(AccessError::HealthUnavailable)
            }
            Err(ureq::Error::Timeout(_)) => Err(AccessError::HealthTimeout),
            Err(_) => Err(AccessError::HealthUnavailable),
        }
    }

    /// Check service health and prove an authenticated read of the Plangraph hub.
    pub fn probe_access(&self) -> Result<(), AccessError> {
        self.check_health()?;
        if !self.is_plangraph() {
            return Err(AccessError::WrongGraph);
        }

        let request = Request {
            query: "query plangraphHub($slug: String) { match { $p: Project { slug: $slug } } return { $p.slug as slug } limit 2 }",
            params: serde_json::json!({"slug": "plangraph"}),
        };
        let body = serde_json::to_vec(&request).map_err(|_| AccessError::ReadUnavailable)?;
        let mut response = self
            .send("query", &body, None)
            .map_err(|error| match error {
                ureq::Error::StatusCode(401) => AccessError::Unauthorized,
                ureq::Error::StatusCode(403) => AccessError::Forbidden,
                ureq::Error::StatusCode(400 | 404 | 405 | 406 | 415 | 426 | 501) => {
                    AccessError::UnsupportedApi
                }
                ureq::Error::Timeout(_) => AccessError::ReadTimeout,
                _ => AccessError::ReadUnavailable,
            })?;
        if !response.status().is_success() {
            return Err(AccessError::ReadUnavailable);
        }
        let value = Self::response_json(&mut response).map_err(|error| match error {
            ureq::Error::Timeout(_) => AccessError::ReadTimeout,
            _ => AccessError::UnsupportedApi,
        })?;
        let (_, rows) = recall::rows(&value).map_err(|_| AccessError::UnsupportedApi)?;
        if let [row] = rows {
            if row["slug"] == "plangraph" {
                return Ok(());
            }
        }
        Err(AccessError::MissingHub)
    }

    /// The graph's active `.pg` schema source (read-only `GET <base>/schema`), so a
    /// host can read back an applied schema without the MCP.
    pub fn schema_source(&self) -> Result<String, Error> {
        let mut response = self
            .agent
            .get(format!("{}/schema", self.base))
            .header("omnigraph-http-api", "0.13")
            .header("Authorization", format!("Bearer {}", self.token))
            .call()
            .map_err(|_| Error::Outage)?;
        let value = Self::response_json(&mut response).map_err(|_| Error::Outage)?;
        value["schema_source"]
            .as_str()
            .map(str::to_owned)
            .ok_or(Error::Unverified)
    }

    /// A lost or malformed write response is ambiguous, never a retry instruction.
    pub fn mutate<P: Serialize>(
        &self,
        request: &Request<'_, P>,
        if_graph_commit: &str,
    ) -> Result<Value, Error> {
        if if_graph_commit.is_empty() || !if_graph_commit.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Error::Conflict);
        }
        self.post("mutate/if-graph-commit", request, Some(if_graph_commit))
    }

    /// Submit a query or conditional write and classify failures for the caller.
    fn post<P: Serialize>(
        &self,
        route: &str,
        body: &P,
        expected: Option<&str>,
    ) -> Result<Value, Error> {
        let failure = || {
            if expected.is_some() {
                Error::Unknown
            } else {
                Error::Outage
            }
        };
        // Serialize before dispatch: serialization failure cannot have committed.
        let body = serde_json::to_vec(body).map_err(|_| Error::Outage)?;
        self.failure.replace(None);
        let mut response = self.send(route, &body, expected).map_err(|e| {
            self.failure.replace(Some(recall::cause(&e)));
            match e {
                ureq::Error::StatusCode(412) => Error::Conflict,
                _ if expected.is_some() => failure(),
                error => read_error(error),
            }
        })?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            self.failure.replace(Some(format!("http={status}")));
            return Err(if expected.is_some() {
                failure()
            } else {
                Error::Unavailable
            });
        }
        Self::response_json(&mut response).map_err(|error| {
            self.failure.replace(Some(recall::cause(&error)));
            if expected.is_some() {
                return failure();
            }
            match read_error(error) {
                Error::Outage => Error::Outage,
                _ => Error::Unverified,
            }
        })
    }

    fn send(
        &self,
        route: &str,
        body: &[u8],
        expected: Option<&str>,
    ) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
        let mut request = self
            .agent
            .post(format!("{}/{route}", self.base))
            .header("omnigraph-http-api", "0.13")
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Content-Type", "application/json");
        if let Some(commit) = expected {
            request = request.header("Omnigraph-If-Graph-Commit", commit);
        }
        let mut response = request
            .config()
            .http_status_as_error(false)
            .build()
            .send(body)?;
        let status = response.status().as_u16();
        self.observe_contract(&mut response);
        if status >= 400 {
            return Err(ureq::Error::StatusCode(status));
        }
        Ok(response)
    }

    /// Record only an explicit compatibility error, leaving successful bodies unread.
    fn observe_contract(&self, response: &mut ureq::http::Response<ureq::Body>) {
        if response.status() == 400
            && Self::response_json(response)
                .is_ok_and(|body| body["code"] == "api_contract_mismatch")
        {
            self.contract_mismatch.set(true);
        }
    }

    /// Parse a bounded answer; a whole-project read is as large as the outage copy allows.
    fn response_json(
        response: &mut ureq::http::Response<ureq::Body>,
    ) -> Result<Value, ureq::Error> {
        bounded_json(response.body_mut(), 64 * 1024 * 1024)
    }
}

/// Read the whole body before parsing, so that the size limit and I/O failures keep their kind.
fn bounded_json(body: &mut ureq::Body, limit: u64) -> Result<Value, ureq::Error> {
    let bytes = body.with_config().limit(limit).read_to_vec()?;
    serde_json::from_slice(&bytes).map_err(ureq::Error::Json)
}

/// Reads fail closed on refusals while connectivity and service failures can fall back.
fn read_error(error: ureq::Error) -> Error {
    match error {
        ureq::Error::StatusCode(500..=599)
        | ureq::Error::ConnectionFailed
        | ureq::Error::HostNotFound
        | ureq::Error::Timeout(_) => Error::Outage,
        ureq::Error::Io(error) if error.kind() != std::io::ErrorKind::InvalidData => Error::Outage,
        _ => Error::Unavailable,
    }
}

/// Identify the retired local MCP listener without querying it.
pub fn retired_mcp_url(base: &str) -> bool {
    base.parse::<ureq::http::Uri>().is_ok_and(|uri| {
        uri.scheme_str() == Some("http")
            && uri.port_u16() == Some(8080)
            && uri.host().is_some_and(loopback)
    })
}

/// Check the graph path after transport normalization.
fn plangraph_graph(base: &str) -> bool {
    base.parse::<ureq::http::Uri>()
        .is_ok_and(|uri| uri.path() == "/graphs/plangraph")
}

/// Admit only TLS or loopback HTTP graph endpoints without credentials in the URL.
fn valid_base(base: &str) -> bool {
    base.parse::<ureq::http::Uri>().is_ok_and(|uri| {
        uri.authority()
            .is_some_and(|authority| !authority.as_str().contains('@'))
            && uri.query().is_none()
            && !base.contains('#')
            && (uri.scheme_str() == Some("https")
                || (uri.scheme_str() == Some("http") && uri.host().is_some_and(loopback)))
    })
}

fn loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

#[cfg(all(test, unix))]
#[path = "http_tests.rs"]
mod tests;

#[cfg(all(test, unix))]
#[path = "http_recall_tests.rs"]
mod recall_tests;

#[cfg(all(test, unix))]
#[path = "http_schema_tests.rs"]
mod schema_tests;
