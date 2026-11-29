//! Shared discovery and JWKS owners for the daemon's admitted Broker services.

use graphit_auth::{
    Service, ServiceBinding, ServiceUseError,
    broker::{BrokerError, BrokerPolicy, BrokerVerifier, VerifierLimits},
    profile::{BrokerService, ProviderKind},
};
use graphit_http::client::{ClientPolicy, Limits as NetworkLimits};
use std::{
    collections::BTreeMap,
    error::Error,
    fmt,
    sync::{Arc, Mutex},
};

/// A verifier is cached data, never authentication or project authorization.
#[derive(Debug)]
pub enum BrokerVerifierCacheError {
    Service(ServiceUseError),
    Broker(BrokerError),
    Poisoned,
}

impl fmt::Display for BrokerVerifierCacheError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Service(_) => "Broker service selection rejected",
            Self::Broker(_) => "Broker verifier configuration rejected",
            Self::Poisoned => "Broker verifier cache poisoned",
        })
    }
}
impl Error for BrokerVerifierCacheError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Service(error) => Some(error),
            Self::Broker(error) => Some(error),
            Self::Poisoned => None,
        }
    }
}
impl From<ServiceUseError> for BrokerVerifierCacheError {
    fn from(error: ServiceUseError) -> Self {
        Self::Service(error)
    }
}

struct Entry {
    revision: u64,
    endpoint: String,
    resource: Option<String>,
    verifier: Arc<BrokerVerifier>,
}

#[derive(Eq, PartialEq, Ord, PartialOrd)]
enum CacheKey {
    Provider(String),
    Native,
}
impl Entry {
    fn matches(&self, revision: u64, endpoint: &str, resource: Option<&str>) -> bool {
        self.revision == revision
            && self.endpoint == endpoint
            && self.resource.as_deref() == resource
    }
}

/// Retain one owner alongside the daemon's configured issuer and service consumers.
///
/// Each provider retains only its current verifier; replacement leaves an old `Arc` alive
/// only while a caller uses it. This owner does not refresh tokens or grant PROJECT access.
pub struct BrokerVerifierCache {
    network: NetworkLimits,
    limits: VerifierLimits,
    allow_loopback_http: bool,
    proxy: Option<String>,
    additional_roots: Vec<Vec<u8>>,
    entries: Mutex<BTreeMap<CacheKey, Arc<Entry>>>,
}
impl BrokerVerifierCache {
    /// Capture explicit network settings once; environment variables are not read.
    pub fn new(
        network: NetworkLimits,
        limits: VerifierLimits,
        allow_loopback_http: bool,
        proxy: Option<&str>,
        additional_roots: &[&[u8]],
    ) -> Self {
        Self {
            network,
            limits,
            allow_loopback_http,
            proxy: proxy.map(str::to_owned),
            additional_roots: additional_roots.iter().map(|root| root.to_vec()).collect(),
            entries: Mutex::new(BTreeMap::new()),
        }
    }

    /// The verifier (discovery and JWKS) of a Broker service's provider, in any Broker mode.
    /// Public metadata grants no authority.
    pub fn get(&self, service: &Service) -> Result<Arc<BrokerVerifier>, BrokerVerifierCacheError> {
        let configured = match &service.provider_config().kind {
            ProviderKind::Broker(configured)
            | ProviderKind::Local {
                broker: Some(configured),
                ..
            } => configured,
            _ => return Err(ServiceUseError::WrongMode.into()),
        };
        // Inventory bindings use the provider's Broker endpoint and MCP resource.
        match service.binding() {
            ServiceBinding::Broker {
                endpoint, resource, ..
            } if endpoint == &configured.endpoint && resource == &configured.mcp_resource => {}
            ServiceBinding::BrokerInventory { .. } => {}
            _ => return Err(ServiceUseError::WrongMode.into()),
        }
        self.resolve(
            CacheKey::Provider(service.provider().to_owned()),
            service.provider_revision(),
            &configured.endpoint,
            configured.mcp_resource.as_deref(),
        )
    }

    /// Resolve cached verifier data for a Runtime caller's current Native binding.
    /// This does not verify a token or grant access: the caller must still use
    /// `authenticate_native`, which rechecks the active profile and binding.
    pub fn get_native(
        &self,
        binding: &BrokerService,
        revision: u64,
    ) -> Result<Arc<BrokerVerifier>, BrokerVerifierCacheError> {
        self.resolve(
            CacheKey::Native,
            revision,
            &binding.endpoint,
            binding.mcp_resource.as_deref(),
        )
    }

    fn resolve(
        &self,
        key: CacheKey,
        revision: u64,
        endpoint: &str,
        resource: Option<&str>,
    ) -> Result<Arc<BrokerVerifier>, BrokerVerifierCacheError> {
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| BrokerVerifierCacheError::Poisoned)?;
        if let Some(entry) = entries
            .get(&key)
            .filter(|entry| entry.matches(revision, endpoint, resource))
        {
            return Ok(Arc::clone(&entry.verifier));
        }
        let entry = if let Some(entry) = entries
            .values()
            .find(|entry| entry.matches(revision, endpoint, resource))
        {
            Arc::clone(entry)
        } else {
            let roots: Vec<&[u8]> = self.additional_roots.iter().map(Vec::as_slice).collect();
            let verifier = Arc::new(
                BrokerVerifier::new(
                    BrokerPolicy {
                        endpoint,
                        mcp_resource: resource,
                        provider_revision: revision,
                        network: ClientPolicy {
                            origin: endpoint,
                            allow_loopback_http: self.allow_loopback_http,
                            proxy: self.proxy.as_deref(),
                            additional_roots: &roots,
                        },
                    },
                    self.network,
                    self.limits,
                )
                .map_err(BrokerVerifierCacheError::Broker)?,
            );
            Arc::new(Entry {
                revision,
                endpoint: endpoint.to_owned(),
                resource: resource.map(str::to_owned),
                verifier,
            })
        };
        let verifier = Arc::clone(&entry.verifier);
        // Each provider and the active Native binding retain only their current
        // entry, sharing the same verifier and warm discovery/JWKS data.
        entries.insert(key, entry);
        Ok(verifier)
    }
}
