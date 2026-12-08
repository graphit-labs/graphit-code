use graphit_auth::{profile::ProfileLimits, store::AuthStore, *};
use graphit_core::{
    artifact_store::{PublicationScope, StoreOwner},
    brand::Brand,
    file_lock::Cancellation,
    installation_identity::InstallationId,
    module_settings::Module,
    project_identity::{ProjectId, ProjectIdentityStore, ProjectMetadata},
    project_paths::{InstallationPaths, ProjectPaths},
    runtime_key::RuntimeKeyOwner,
    version_context::{Checkout, VersionContext},
};
use graphit_hub::{native::ContentLimits, policy::RequestContext};
use graphit_records::{
    answer_store::{model::*, *},
    memory_store::{MemoryStoreReadLimits, MemoryStoreWriteLimits},
};
use std::{
    num::{NonZeroU32, NonZeroU64, NonZeroUsize},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

pub fn request(cancel: &Cancellation) -> RequestContext<'_> {
    RequestContext::new(
        ContentLimits {
            max_input_bytes: 1048576,
            max_output_bytes: 1048576,
            max_depth: 64,
            max_nodes: 65536,
            max_scalar_bytes: 65536,
            max_collection_entries: 65536,
        },
        cancel,
        Instant::now() + Duration::from_secs(120),
    )
    .unwrap()
}
pub fn read_limits() -> MemoryStoreReadLimits {
    MemoryStoreReadLimits {
        max_query_bytes: NonZeroUsize::new(4 * 1024 * 1024).unwrap(),
        batch_rows: NonZeroU32::new(16).unwrap(),
    }
}
pub fn write_limits() -> MemoryStoreWriteLimits {
    MemoryStoreWriteLimits {
        max_input_bytes: NonZeroUsize::new(1024 * 1024).unwrap(),
        max_row_bytes: NonZeroUsize::new(2 * 1024 * 1024).unwrap(),
        read: read_limits(),
    }
}

/// What an Answer user holds: its USER scope, shared Answers and Memory.
pub const PERMISSIONS: [Permission; 6] = [
    Permission::ReadUser,
    Permission::MutateUser,
    Permission::Read(Module::Answer),
    Permission::MutateModule(Module::Answer),
    Permission::Read(Module::Memory),
    Permission::WriteMemory,
];

fn private(path: &Path) -> std::path::PathBuf {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    match graphit_fs::create_private_directory(path) {
        Ok(_) => (),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(error) => panic!("private credential root: {error}"),
    }
    path.to_owned()
}

/// One project and two installations: each installation's runtime owner is a distinct caller
/// with its own actor and local USER scope, acting in the same project.
pub struct Fixture {
    pub project: PublicationScope,
    pub paths: ProjectPaths,
    pub version: VersionContext,
    callers: Vec<(PublicationScope, Arc<RuntimeKeyOwner>)>,
    _temp: tempfile::TempDir,
}
impl Fixture {
    pub fn new(ctx: &RequestContext<'_>) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join("project");
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(&root).unwrap();
        let install =
            InstallationPaths::resolve(Brand::default(), &root, Some(&home), None).unwrap();
        private(install.root());
        let paths = ProjectPaths::at(&root, &install).unwrap();
        let root = paths.root().to_owned();
        let project_id = "01KSH1CRFFG8Z74B5ZS78WW810".parse().unwrap();
        ProjectIdentityStore::at(&paths)
            .writer(Duration::from_secs(5), ctx.snapshot().cancellation())
            .unwrap()
            .ensure_with_id(&ProjectMetadata::new("answer-fixture").unwrap(), project_id)
            .unwrap();
        // Each caller has its own installation (home), so its own actor and local USER scope.
        let callers = ["answer-owner", "answer-colleague"]
            .into_iter()
            .map(|id| {
                let home = temp.path().join(id);
                std::fs::create_dir(&home).unwrap();
                let install =
                    InstallationPaths::resolve(Brand::default(), &root, Some(&home), None).unwrap();
                let runtime = Arc::new(
                    RuntimeKeyOwner::start(private(install.root()), ctx.snapshot()).unwrap(),
                );
                let installation = PublicationScope::installation(
                    &install,
                    InstallationId::new(id).unwrap(),
                    [root.clone()],
                )
                .unwrap();
                (installation, runtime)
            })
            .collect();
        let project = PublicationScope::project(&paths, project_id).unwrap();
        let version = VersionContext::select(&paths, Checkout::NonGit, "main", None, "").unwrap();
        Self {
            project,
            paths,
            version,
            callers,
            _temp: temp,
        }
    }
    pub fn project_id(&self) -> ProjectId {
        match self.project.owner() {
            StoreOwner::Project { project_id } => *project_id,
            _ => panic!("PROJECT"),
        }
    }
    pub fn select(&mut self, version: &str) {
        self.version =
            VersionContext::select(&self.paths, Checkout::NonGit, version, None, "").unwrap();
    }
    pub fn selection(&self) -> ProjectSelection<'_> {
        ProjectSelection {
            scope: &self.project,
            version: &self.version,
        }
    }
    fn issuer(&self, caller: usize) -> RoleIssuer {
        let (installation, runtime) = &self.callers[caller];
        let store = AuthStore::new(installation.owner_root(), ProfileLimits::default()).unwrap();
        let policy = AuthPolicy {
            runtime: PERMISSIONS.to_vec(),
            ..AuthPolicy::default()
        };
        RoleIssuer::new(installation, Arc::clone(runtime), Arc::new(store), policy).unwrap()
    }
    /// Caller `caller` (0 is the owner, 1 a colleague) admitted to its USER scope and to the
    /// selected project version.
    pub fn caller(&self, caller: usize) -> Principal {
        self.issuer(caller)
            .installation_principal()
            .with_project(self.selection())
            .unwrap()
    }
    pub fn owner(&self) -> Principal {
        self.caller(0)
    }
    pub fn colleague(&self) -> Principal {
        self.caller(1)
    }
}

pub fn actor(principal: &Principal) -> String {
    principal.actor().identifier().to_string()
}
pub fn new_answer(question: &str, document: &str) -> NewAnswer {
    NewAnswer {
        question: question.into(),
        document: document.into(),
        title: None,
        origin: AnswerOrigin::Agent {
            binding: "codex".into(),
            session_id: Some("session-1".into()),
        },
        references: None,
    }
}
pub fn rev(value: u64) -> NonZeroU64 {
    NonZeroU64::new(value).unwrap()
}
pub fn page(offset: usize, limit: usize) -> AnswerPage {
    AnswerPage {
        offset,
        limit: NonZeroUsize::new(limit).unwrap(),
    }
}
pub fn turn(id: &str, from: u64, intent: AnswerIntent, quote: Option<AnswerQuote>) -> AnswerTurn {
    AnswerTurn {
        turn_id: id.into(),
        intent,
        instruction: format!("instruction {id}"),
        quote,
        reply: format!("reply {id}"),
        binding: Some("codex".into()),
        model: Some("model-a".into()),
        from_revision: from,
        to_revision: from + 1,
    }
}
pub fn quote(document: &str, text: &str) -> AnswerQuote {
    let start = document.find(text).unwrap();
    AnswerQuote {
        text: text.into(),
        start: start as u64,
        end: (start + text.len()) as u64,
    }
}
pub fn full() -> AnswerGetOptions {
    AnswerGetOptions {
        history: true,
        thread: true,
    }
}
