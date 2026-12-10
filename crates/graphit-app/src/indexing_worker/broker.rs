//! The Broker's worker job API, called with the worker's long-lived credential.
use super::wire::{
    CompleteRequest, HeartbeatRequest, HeartbeatResponse, LeaseRequest, LeasedJob,
    WorkerRegistration,
};
use secrecy::{ExposeSecret, SecretString};
use serde::{Serialize, de::DeserializeOwned};
use std::{io, time::Duration};

/// Why a Broker call failed.
#[derive(Debug)]
pub enum BrokerError {
    /// The lease is gone (`lease_lost`) or the job was cancelled (`cancelled`): stop.
    Lost(String),
    /// Any other refusal, with the Broker's error code.
    Refused(u16, String),
    Transport(String),
}
impl std::fmt::Display for BrokerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Lost(code) => write!(f, "job lost: {code}"),
            Self::Refused(status, code) => write!(f, "Broker refused ({status}): {code}"),
            Self::Transport(error) => write!(f, "Broker unreachable: {error}"),
        }
    }
}
impl std::error::Error for BrokerError {}

pub struct BrokerClient {
    endpoint: String,
    credential: SecretString,
    http: reqwest::Client,
}

/// `https://…`, or `http://` to a loopback host.
pub fn valid_endpoint(endpoint: &str) -> bool {
    let Ok(url) = url::Url::parse(endpoint) else {
        return false;
    };
    let loopback = matches!(
        url.host(),
        Some(url::Host::Ipv4(ip)) if ip.is_loopback()
    ) || matches!(url.host(), Some(url::Host::Ipv6(ip)) if ip.is_loopback())
        || url.host_str() == Some("localhost");
    url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && (url.scheme() == "https" || (url.scheme() == "http" && loopback))
}

impl BrokerClient {
    pub fn new(endpoint: &str, credential: SecretString) -> io::Result<Self> {
        if !valid_endpoint(endpoint) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the Broker endpoint must be https (or http on loopback)",
            ));
        }
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(io::Error::other)?;
        Ok(Self {
            endpoint: endpoint.trim_end_matches('/').to_owned(),
            credential,
            http,
        })
    }
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    async fn call<B: Serialize, R: DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: &B,
        timeout: Duration,
    ) -> Result<Option<R>, BrokerError> {
        let response = self
            .http
            .request(method, format!("{}{path}", self.endpoint))
            .bearer_auth(self.credential.expose_secret())
            .json(body)
            .timeout(timeout)
            .send()
            .await
            .map_err(|e| BrokerError::Transport(e.without_url().to_string()))?;
        let status = response.status();
        if status == reqwest::StatusCode::NO_CONTENT {
            return Ok(None);
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|e| BrokerError::Transport(e.without_url().to_string()))?;
        if status.is_success() {
            return serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| BrokerError::Transport(format!("invalid Broker response: {e}")));
        }
        let code = graphit_auth::broker::error_code(&bytes).unwrap_or_else(|| "error".into());
        if status == reqwest::StatusCode::CONFLICT
            && matches!(code.as_str(), "lease_lost" | "cancelled")
        {
            return Err(BrokerError::Lost(code));
        }
        Err(BrokerError::Refused(status.as_u16(), code))
    }

    /// Replaces the project version's service mesh document.
    pub async fn put_mesh(
        &self,
        project: &str,
        version: &str,
        document: &graphit_mesh::MeshDocument,
    ) -> Result<(), BrokerError> {
        let version: String = url::form_urlencoded::byte_serialize(version.as_bytes()).collect();
        self.call::<_, serde_json::Value>(
            reqwest::Method::PUT,
            &format!("/v1/mesh/projects/{project}?version={version}"),
            document,
            Duration::from_secs(30),
        )
        .await
        .map(|_| ())
    }

    pub async fn register(
        &self,
        worker: &str,
        input: &WorkerRegistration,
    ) -> Result<(), BrokerError> {
        self.call::<_, serde_json::Value>(
            reqwest::Method::PUT,
            &format!("/v1/indexing/workers/{worker}"),
            input,
            Duration::from_secs(20),
        )
        .await
        .map(|_| ())
    }
    /// Waits up to `request.wait_ms` for a job.
    pub async fn lease(&self, request: &LeaseRequest) -> Result<Option<LeasedJob>, BrokerError> {
        self.call(
            reqwest::Method::POST,
            "/v1/indexing/jobs/lease",
            request,
            Duration::from_millis(request.wait_ms) + Duration::from_secs(20),
        )
        .await
    }
    pub async fn heartbeat(
        &self,
        job: &str,
        request: &HeartbeatRequest,
    ) -> Result<HeartbeatResponse, BrokerError> {
        self.call(
            reqwest::Method::POST,
            &format!("/v1/indexing/jobs/{job}/heartbeat"),
            request,
            Duration::from_secs(20),
        )
        .await?
        .ok_or_else(|| BrokerError::Transport("empty heartbeat response".into()))
    }
    pub async fn complete(&self, job: &str, request: &CompleteRequest) -> Result<(), BrokerError> {
        self.call::<_, serde_json::Value>(
            reqwest::Method::POST,
            &format!("/v1/indexing/jobs/{job}/complete"),
            request,
            Duration::from_secs(30),
        )
        .await
        .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_go_only_over_https_or_loopback() {
        assert!(valid_endpoint("https://broker.example.com"));
        assert!(valid_endpoint("http://127.0.0.1:8792"));
        assert!(valid_endpoint("http://localhost:8792/"));
        assert!(!valid_endpoint("http://broker.example.com"));
        assert!(!valid_endpoint("https://user:pw@broker.example.com"));
        assert!(!valid_endpoint("ftp://broker"));
    }
}
