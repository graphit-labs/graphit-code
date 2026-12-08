//! Remote S3 storage for Task, Memory and Answer records, resolved by the application.
use crate::principal::Principal;
use graphit_core::{installation_identity::InstallationId, project_identity::ProjectId};
use std::{collections::HashMap, future::Future, io, pin::Pin, sync::Arc, time::Instant};

#[derive(Clone)]
pub struct RemoteRecordStorage {
    /// Stable physical destination fingerprint; excludes renewable credentials.
    pub corpus_key: String,
    pub uri: String,
    pub credentials: object_store::aws::AwsCredentialProvider,
    pub storage_options: Arc<HashMap<String, String>>,
    pub expires_at: Option<Instant>,
}
impl RemoteRecordStorage {
    pub fn check(&self) -> io::Result<()> {
        if self
            .expires_at
            .is_some_and(|expiry| Instant::now() >= expiry)
        {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "record storage credentials expired",
            ))
        } else {
            Ok(())
        }
    }
}

/// Which record corpus a principal opens.
#[derive(Clone, Debug)]
pub enum RecordStorageScope {
    Project {
        project_id: ProjectId,
        /// `"memory"`, `"task"` or `"answer"`.
        module: &'static str,
    },
    /// One corpus of the principal's USER namespace.
    User {
        installation_id: InstallationId,
        /// `"memory"` or `"answer"`.
        module: &'static str,
    },
}

/// Discovery and STS transport supplied by the application.
pub trait RecordStorageResolver: Send + Sync {
    fn resolve<'a>(
        &'a self,
        principal: &'a Principal,
        scope: RecordStorageScope,
    ) -> Pin<Box<dyn Future<Output = io::Result<Option<RemoteRecordStorage>>> + Send + 'a>>;
}
