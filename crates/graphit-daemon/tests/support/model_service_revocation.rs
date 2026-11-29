//! Provider service revocation shared by Models and Memory fixtures.
use graphit_auth::{
    profile::AiService,
    store::{self, AuthPublicationEffect},
};

/// Disable the provider's embedding service; services selected afterwards are refused.
#[allow(
    dead_code,
    reason = "shared fixture; service revocation is exercised by model and project memory tests"
)]
pub fn revoke_service(store: &store::AuthStore) {
    let result = store
        .mutate(|doc| {
            let provider = doc.provider("service").unwrap();
            let mut config = provider.config().clone();
            config.embedding = AiService::Disabled;
            let now = provider.updated_at() + 1;
            doc.update_provider("service", config, now)
        })
        .unwrap();
    assert_eq!(result, AuthPublicationEffect::Applied);
}
