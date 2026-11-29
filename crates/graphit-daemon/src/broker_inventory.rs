//! Publish the captured installation's historical inventory with real Auth and HTTP gates.
//! This SDK does not grant Broker access or describe live presence.
#![cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]

use crate::{
    auth_startup::DaemonAuth,
    maintained_inventory::{MaintainedProjectVersions, read_maintained_inventory},
};
use graphit_auth::{Principal, Service, ServiceBinding, ServicePurpose, ServiceUseError};
use graphit_core::{artifact_store::StoreOwner, installation_identity::InstallationId};
use graphit_http::client::{
    BoundedClient, GuardedNetworkError, NetworkEffect, NetworkError, NetworkRequest,
    NetworkRequestContext,
};
use graphit_hub::policy::RequestContext;
use http::{HeaderMap, HeaderValue, Method, header};
use serde::{
    Serialize, Serializer,
    ser::{SerializeSeq, SerializeStruct},
};
use std::{error::Error, fmt, io};
use url::Url;

/// Real admission causes remain available without appearing in diagnostics.
pub enum InventoryAdmissionFailure {
    Auth(ServiceUseError),
    Scope(io::Error),
    UnexpectedBinding,
}
impl fmt::Debug for InventoryAdmissionFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Auth(_) => "Auth",
            Self::Scope(_) => "Scope",
            Self::UnexpectedBinding => "UnexpectedBinding",
        })
    }
}
impl fmt::Display for InventoryAdmissionFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}
impl Error for InventoryAdmissionFailure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Auth(e) => Some(e),
            Self::Scope(e) => Some(e),
            Self::UnexpectedBinding => None,
        }
    }
}

fn recheck(
    service: &Service,
    original: &RequestContext<'_>,
) -> Result<(), InventoryAdmissionFailure> {
    service.check().map_err(InventoryAdmissionFailure::Auth)?;
    original
        .snapshot()
        .check()
        .map_err(InventoryAdmissionFailure::Scope)
}
/// The Broker inventory endpoint and bearer of the InventoryPublish service.
fn inventory_target(service: &Service) -> Result<(&str, &str), InventoryAdmissionFailure> {
    match service.binding() {
        ServiceBinding::BrokerInventory {
            purpose: ServicePurpose::InventoryPublish,
            endpoint,
            ..
        } => Ok((
            endpoint,
            service
                .credential()
                .ok_or(InventoryAdmissionFailure::UnexpectedBinding)?,
        )),
        _ => Err(InventoryAdmissionFailure::UnexpectedBinding),
    }
}
fn inventory_url(endpoint: &str, id: &InstallationId) -> Result<Url, ()> {
    let mut url = Url::parse(endpoint).map_err(|_| ())?;
    url.path_segments_mut()
        .map_err(|_| ())?
        .pop_if_empty()
        .extend(["v1", "instances", id.as_str(), "inventory"]);
    Ok(url)
}

/// Failures preserve real causes and the possibility of a write after native send.
pub enum OwnInventoryPublicationFailure {
    Admission {
        source: InventoryAdmissionFailure,
        effect: NetworkEffect,
    },
    Snapshot {
        source: io::Error,
        effect: NetworkEffect,
    },
    Encoding {
        source: serde_json::Error,
        effect: NetworkEffect,
    },
    Network {
        source: NetworkError,
        effect: NetworkEffect,
    },
    InvalidResponse {
        effect: NetworkEffect,
    },
    /// The Broker's error `code`; clients decide on the code, never the status.
    Remote {
        code: String,
        effect: NetworkEffect,
    },
}
impl OwnInventoryPublicationFailure {
    pub fn effect(&self) -> NetworkEffect {
        match self {
            Self::Admission { effect, .. }
            | Self::Snapshot { effect, .. }
            | Self::Encoding { effect, .. }
            | Self::Network { effect, .. }
            | Self::InvalidResponse { effect }
            | Self::Remote { effect, .. } => *effect,
        }
    }
    fn admission(source: InventoryAdmissionFailure, effect: NetworkEffect) -> Self {
        Self::Admission { source, effect }
    }
}
impl fmt::Debug for OwnInventoryPublicationFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Admission { effect, .. } => {
                f.debug_struct("Admission").field("effect", effect).finish()
            }
            Self::Snapshot { effect, .. } => {
                f.debug_struct("Snapshot").field("effect", effect).finish()
            }
            Self::Encoding { effect, .. } => {
                f.debug_struct("Encoding").field("effect", effect).finish()
            }
            Self::Network { source, effect } => f
                .debug_struct("Network")
                .field("source", source)
                .field("effect", effect)
                .finish(),
            Self::InvalidResponse { effect } => f
                .debug_struct("InvalidResponse")
                .field("effect", effect)
                .finish(),
            Self::Remote { code, effect } => f
                .debug_struct("Remote")
                .field("code", code)
                .field("effect", effect)
                .finish(),
        }
    }
}
impl fmt::Display for OwnInventoryPublicationFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}
impl Error for OwnInventoryPublicationFailure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Admission { source, .. } => Some(source),
            Self::Snapshot { source, .. } => Some(source),
            Self::Encoding { source, .. } => Some(source),
            Self::Network { source, .. } => Some(source),
            _ => None,
        }
    }
}

struct PublishProjects<'a>(&'a [MaintainedProjectVersions]);
impl Serialize for PublishProjects<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut sequence = serializer.serialize_seq(Some(self.0.len()))?;
        for project in self.0 {
            sequence.serialize_element(&PublishProject(project))?;
        }
        sequence.end()
    }
}
struct PublishProject<'a>(&'a MaintainedProjectVersions);
impl Serialize for PublishProject<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut fields = serializer.serialize_struct("Project", 2)?;
        fields.serialize_field("project_id", &self.0.project_id)?;
        fields.serialize_field("versions", &self.0.versions)?;
        fields.end()
    }
}
#[derive(Serialize)]
struct PublishBody<'a> {
    projects: PublishProjects<'a>,
}

struct InventoryBodyWriter<'a, 'b> {
    bytes: Vec<u8>,
    limit: usize,
    original: &'a RequestContext<'b>,
}
impl io::Write for InventoryBodyWriter<'_, '_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.original.snapshot().check()?;
        let end = self
            .bytes
            .len()
            .checked_add(bytes.len())
            .ok_or(io::ErrorKind::FileTooLarge)?;
        if end > self.limit {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        if end > self.bytes.capacity() {
            let capacity = end.max(self.bytes.capacity().saturating_mul(2).min(self.limit));
            self.bytes
                .try_reserve_exact(capacity - self.bytes.len())
                .map_err(|source| io::Error::new(io::ErrorKind::OutOfMemory, source))?;
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        // Every write is complete or fails. Retrying Interrupted would hide cancellation.
        self.write(bytes).map(|_| ())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.original.snapshot().check()
    }
}
fn encode_inventory(
    projects: &[MaintainedProjectVersions],
    client: &BoundedClient,
    original: &RequestContext<'_>,
) -> Result<Vec<u8>, serde_json::Error> {
    let mut writer = InventoryBodyWriter {
        bytes: Vec::new(),
        limit: client.request_body_bytes(),
        original,
    };
    serde_json::to_writer(
        &mut writer,
        &PublishBody {
            projects: PublishProjects(projects),
        },
    )?;
    Ok(writer.bytes)
}

/// Publish all historical Core inventory with `principal`'s InventoryPublish service.
/// The Broker confirms with 204. `max_document_bytes` is the existing Core reader bound.
/// Encoding uses this client's own request body limit; no request is retried or
/// interpreted as rolled back after native send.
pub async fn publish_maintained_inventory(
    client: &BoundedClient,
    service: &DaemonAuth,
    principal: &Principal,
    original: &RequestContext<'_>,
    max_document_bytes: usize,
) -> Result<(), OwnInventoryPublicationFailure> {
    let not_sent = NetworkEffect::NotSent;
    let admission = |e| OwnInventoryPublicationFailure::admission(e, not_sent);
    original
        .snapshot()
        .check()
        .map_err(|e| admission(InventoryAdmissionFailure::Scope(e)))?;
    let StoreOwner::Installation { installation_id } = service.installation().owner() else {
        return Err(admission(InventoryAdmissionFailure::UnexpectedBinding));
    };
    let selected = service
        .issuer()
        .service(principal, ServicePurpose::InventoryPublish)
        .map_err(|e| admission(InventoryAdmissionFailure::Auth(e)))?;
    let mut gate = || recheck(&selected, original);
    gate().map_err(admission)?;
    let observed = read_maintained_inventory(service, original.snapshot(), max_document_bytes);
    gate().map_err(admission)?;
    let snapshot = observed.map_err(|source| OwnInventoryPublicationFailure::Snapshot {
        source,
        effect: not_sent,
    })?;
    if &snapshot.installation_id != installation_id {
        return Err(admission(InventoryAdmissionFailure::UnexpectedBinding));
    }
    let encoded = encode_inventory(&snapshot.projects, client, original);
    gate().map_err(admission)?;
    let body = encoded.map_err(|source| OwnInventoryPublicationFailure::Encoding {
        source,
        effect: not_sent,
    })?;
    let (endpoint, credential) = inventory_target(&selected).map_err(admission)?;
    let url = inventory_url(endpoint, installation_id)
        .map_err(|_| admission(InventoryAdmissionFailure::UnexpectedBinding))?;
    let mut bearer = HeaderValue::from_str(&format!("Bearer {credential}")).map_err(|_| {
        OwnInventoryPublicationFailure::Network {
            source: NetworkError::Encoding,
            effect: not_sent,
        }
    })?;
    bearer.set_sensitive(true);
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, bearer);
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    let response = client
        .execute_guarded(
            NetworkRequest {
                method: Method::PUT,
                url: url.as_str(),
                headers: &headers,
                body: &body,
            },
            NetworkRequestContext::with_deadline(original.deadline(), original.cancellation()),
            &mut gate,
        )
        .await
        .map_err(|error| match error {
            GuardedNetworkError::Network { source, effect } => {
                OwnInventoryPublicationFailure::Network { source, effect }
            }
            GuardedNetworkError::Admission { source, effect } => {
                OwnInventoryPublicationFailure::Admission { source, effect }
            }
        })?;
    let effect = NetworkEffect::MayHaveApplied;
    gate().map_err(|e| OwnInventoryPublicationFailure::admission(e, effect))?;
    let result = if response.status().as_u16() == 204 {
        Ok(())
    } else {
        Err(match graphit_auth::broker::error_code(response.body()) {
            Some(code) => OwnInventoryPublicationFailure::Remote { code, effect },
            None => OwnInventoryPublicationFailure::InvalidResponse { effect },
        })
    };
    gate().map_err(|e| OwnInventoryPublicationFailure::admission(e, effect))?;
    result
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
