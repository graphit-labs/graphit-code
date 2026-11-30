//! Configured Incoming MCP access for Knowledge conversations.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
use graphit_ai::knowledge_conversation::ConversationLimits;
use graphit_auth::broker::{BrokerVerifier, project_access::BrokerProjectAccess};
use std::sync::Arc;

/// Startup configuration selects existing clients; it does not authenticate a request.
pub struct ConversationAccess {
    pub providers: Vec<(String, Arc<BrokerVerifier>)>,
    pub backend: Arc<BrokerProjectAccess>,
    pub limits: ConversationLimits,
}
