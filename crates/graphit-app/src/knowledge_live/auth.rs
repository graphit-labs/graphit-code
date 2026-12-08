//! Knowledge history access for the installation owner or one USER namespace.
use graphit_auth::{AuthError, Permission, Principal, authorize};
use graphit_core::{
    artifact_store::{PublicationScope, StoreOwner},
    module_settings::Module,
};
use graphit_daemon::auth_startup::DaemonAuth;
use graphit_hub::policy::RequestContext;
use std::io;

pub(crate) struct Access<'a> {
    original: &'a RequestContext<'a>,
    scope: PublicationScope,
    principal: Principal,
    /// USER history needs the USER permissions in addition to Knowledge ones.
    user: bool,
}
impl<'a> Access<'a> {
    pub(crate) fn service(
        auth: &'a DaemonAuth,
        credential: &str,
        original: &'a RequestContext<'a>,
    ) -> io::Result<Self> {
        original.check()?;
        let principal = auth
            .issuer()
            .authenticate_runtime(credential)
            .map_err(auth_error)?;
        let scope = auth.installation();
        if !matches!(scope.owner(), StoreOwner::Installation { .. }) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let value = Self {
            original,
            scope: scope.clone(),
            principal,
            user: false,
        };
        value.read()?;
        Ok(value)
    }
    pub(crate) fn user(
        principal: &Principal,
        original: &'a RequestContext<'a>,
    ) -> io::Result<Self> {
        let scope = principal.user().map_err(auth_error)?;
        if !matches!(scope.owner(), StoreOwner::User { .. }) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let value = Self {
            original,
            scope: scope.clone(),
            principal: principal.clone(),
            user: true,
        };
        value.read()?;
        Ok(value)
    }
    pub(crate) fn original(&self) -> &'a RequestContext<'a> {
        self.original
    }
    pub(crate) fn scope(&self) -> &PublicationScope {
        &self.scope
    }
    /// The admitted caller, whose USER scope keeps the session's Answers.
    pub(crate) fn principal(&self) -> &Principal {
        &self.principal
    }
    pub(crate) fn read(&self) -> io::Result<()> {
        self.original.check()?;
        if self.user {
            authorize(&self.principal, Permission::ReadUser).map_err(auth_error)?;
        }
        authorize(&self.principal, Permission::Read(Module::Knowledge)).map_err(auth_error)
    }
    pub(crate) fn write(&self) -> io::Result<()> {
        self.read()?;
        if self.user {
            authorize(&self.principal, Permission::MutateUser).map_err(auth_error)?;
        }
        authorize(&self.principal, Permission::MutateModule(Module::Knowledge)).map_err(auth_error)
    }
}

fn auth_error(error: AuthError) -> io::Error {
    let kind = match error {
        AuthError::Denied | AuthError::Expired => io::ErrorKind::PermissionDenied,
        AuthError::Request => io::ErrorKind::Interrupted,
        AuthError::Invalid => io::ErrorKind::InvalidInput,
        AuthError::Unavailable => io::ErrorKind::Other,
    };
    io::Error::new(kind, error)
}
