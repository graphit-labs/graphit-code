//! Authentication and authority: one [`Principal`] per caller, checked with [`authorize`].
pub mod broker;
mod instruction_overrides;
mod issuer;
mod policy;
mod principal;
pub mod profile;
pub mod profile_manager;
mod record_storage;
mod services;
pub mod store;

pub use instruction_overrides::broker_origin;
pub use issuer::{IssuedRole, RoleBearer, RoleIssuer};
pub use policy::{AuthError, AuthPolicy, ExternalEffect, Permission, RoleDefinition, WebPolicy};
pub use principal::{
    Actor, BrokerIdentity, KnownActor, Principal, PrincipalKind, ProjectSelection, RunId, authorize,
};
pub use record_storage::{RecordStorageResolver, RecordStorageScope, RemoteRecordStorage};
pub use services::{
    S3Credential, Service, ServiceBinding, ServiceMode, ServicePurpose, ServiceUseError,
    StandaloneS3,
};
