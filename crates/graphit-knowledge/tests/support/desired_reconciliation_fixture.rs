//! Real setup shared only by this composition's public and private tests.
use graphit_auth::*;
use graphit_auth::{profile::ProfileLimits, store::AuthStore};
use graphit_core::{
    artifact_store::{ProjectSelectionLimits, PublicationScope, SourceReadLimits},
    brand::Brand,
    file_lock::Cancellation,
    installation_identity::InstallationId,
    module_settings::Module,
    project_paths::{InstallationPaths, ProjectPaths},
    runtime_key::RuntimeKeyOwner,
    version_context::{Checkout, VersionContext},
};
use graphit_hub::{native::ContentLimits, policy::RequestContext};
use std::{
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

pub fn n(v: usize) -> NonZeroUsize {
    NonZeroUsize::new(v).unwrap()
}
pub fn request(cancel: &Cancellation) -> RequestContext<'_> {
    request_deadline(cancel, Instant::now() + Duration::from_secs(180))
}
pub fn request_deadline(cancel: &Cancellation, deadline: Instant) -> RequestContext<'_> {
    RequestContext::new(
        ContentLimits {
            max_depth: 32,
            max_input_bytes: 65536,
            max_output_bytes: 65536,

            max_nodes: 65536,
            max_scalar_bytes: 4096,
            max_collection_entries: 128,
        },
        cancel,
        deadline,
    )
    .unwrap()
}
pub fn permissions() -> Vec<Permission> {
    vec![
        Permission::Read(Module::Memory),
        Permission::Read(Module::Task),
        Permission::Read(Module::Knowledge),
        Permission::MutateModule(Module::Knowledge),
        Permission::WriteMemory,
        Permission::WriteTask,
    ]
}

pub struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    runtime: Arc<RuntimeKeyOwner>,
    installation: PublicationScope,

    pub project: PublicationScope,

    version: VersionContext,
}
impl Fixture {
    pub fn new(ctx: &RequestContext<'_>) -> Self {
        Self::with_version(ctx, "")
    }
    pub fn with_version(ctx: &RequestContext<'_>, version_name: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let home = dir.path().join("home");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&home).unwrap();
        let install = InstallationPaths::resolve(
            Brand::new("knowledge-test").unwrap(),
            &root,
            Some(&home),
            None,
        )
        .unwrap();
        std::fs::create_dir_all(install.root().parent().unwrap()).unwrap();
        drop(graphit_fs::create_private_directory(install.root()).unwrap());
        let runtime =
            Arc::new(RuntimeKeyOwner::start(install.root().to_owned(), ctx.snapshot()).unwrap());
        let paths = ProjectPaths::at(&root, &install).unwrap();

        let installation = PublicationScope::installation(
            &install,
            InstallationId::new("local-installation").unwrap(),
            [paths.root().to_owned()],
        )
        .unwrap();
        let project =
            PublicationScope::project(&paths, "01KSH1CRFFG8Z74B5ZS78WW808".parse().unwrap())
                .unwrap();
        let version =
            VersionContext::select(&paths, Checkout::NonGit, version_name, None, "").unwrap();

        Self {
            _dir: dir,
            root,
            runtime,
            installation,

            project,

            version,
        }
    }
    pub fn realm(&self) -> &PublicationScope {
        &self.installation
    }
    pub fn scope(&self) -> ProjectSelection<'_> {
        self.scope_for(&self.version)
    }
    pub fn named_version(&self, name: &str) -> VersionContext {
        let install = InstallationPaths::resolve(
            self.installation.brand().clone(),
            &self.root,
            None,
            Some(self.installation.owner_root()),
        )
        .unwrap();
        let paths = ProjectPaths::at(&self.root, &install).unwrap();
        VersionContext::select(&paths, Checkout::NonGit, name, None, "").unwrap()
    }
    pub fn scope_for<'a>(&'a self, version: &'a VersionContext) -> ProjectSelection<'a> {
        ProjectSelection {
            scope: &self.project,
            version,
        }
    }
    pub fn issuer(&self) -> RoleIssuer {
        self.issuer_permissions(&permissions())
    }
    pub fn issuer_permissions(&self, perms: &[Permission]) -> RoleIssuer {
        let store =
            AuthStore::new(self.installation.owner_root(), ProfileLimits::default()).unwrap();
        let policy = AuthPolicy {
            runtime: perms.to_vec(),
            ..AuthPolicy::default()
        };
        RoleIssuer::new(self.realm(), self.runtime.clone(), Arc::new(store), policy).unwrap()
    }
    /// The installation owner acting in this fixture's project and version.
    pub fn principal(&self) -> Principal {
        self.principal_for(&self.version)
    }
    pub fn principal_for(&self, version: &VersionContext) -> Principal {
        self.issuer()
            .installation_principal()
            .with_project(self.scope_for(version))
            .unwrap()
    }
    /// The installation owner in this project with only `perms`.
    pub fn principal_with(&self, perms: &[Permission]) -> Principal {
        self.issuer_permissions(perms)
            .installation_principal()
            .with_project(self.scope())
            .unwrap()
    }
}

use super::knowledge::{
    desired_corpus::{
        KnowledgeDesiredPreparationLimits as Preparation, KnowledgeSourceCaptureLimits as Capture,
    },
    document::DocumentParseLimits,
    native_document_mapping::NativeAuthoredMappingLimits,
    publication_metadata::PublicationMetadataLimits,
    settings::KnowledgeSettingsLimits,
};
use graphit_core::config::{ConfigDocument, ConfigKey, ConfigSnapshot, ConfigSource};
pub fn capture_limits() -> Capture {
    Capture {
        settings: KnowledgeSettingsLimits {
            max_input_bytes: n(4096),
            max_docs_dir_bytes: n(4096),
            max_path_components: n(32),
            max_extension_tokens: n(64),
            max_extensions: n(64),
            max_extension_bytes: n(128),
            max_projection_bytes: n(4096),
        },
        selection: ProjectSelectionLimits {
            max_input_items: 128,
            max_input_bytes: 65536,

            max_selected_file_bytes: 4096,
            max_control_file_bytes: 4096,
        },
        read: SourceReadLimits::new(4096, 4096, 65536).unwrap(),
    }
}
pub fn preparation() -> Preparation {
    Preparation {
        parser: DocumentParseLimits {
            max_document_bytes: n(4096),
            max_input_bytes: n(4096),
            max_frontmatter_bytes: n(4096),
            max_yaml_events: n(256),
            max_markdown_events: n(256),
            max_yaml_depth: n(16),
            max_scalar_bytes: n(4096),
            max_links: n(128),
            max_projection_bytes: n(65536),
            max_summary_bytes: n(1024),
        },
        metadata: PublicationMetadataLimits {
            max_input_bytes: n(4096),
            max_title_bytes: n(1024),
            max_kind_bytes: n(1024),
            max_description_bytes: n(1024),
            max_effective_summary_bytes: n(1024),
            max_effective_metadata_bytes: n(8192),
            max_owned_metadata_bytes: n(8192),
            max_root_entries: n(128),
            max_typed_nodes: n(256),
            max_typed_depth: n(16),
            max_typed_scalar_bytes: n(4096),
            max_typed_events: n(512),
            max_typed_lookahead_characters: n(4096),
            max_typed_flow_depth: n(16),
        },
        mapping: NativeAuthoredMappingLimits {
            max_field_bytes: n(4096),
            max_uri_bytes: n(4096),
            max_target_bytes: n(4096),
        },
    }
}
pub fn config(entries: &[(&str, serde_json::Value)]) -> ConfigSnapshot {
    config_brand(entries, Brand::new("knowledge-test").unwrap())
}
pub fn config_brand(entries: &[(&str, serde_json::Value)], brand: Brand) -> ConfigSnapshot {
    ConfigSnapshot::new(
        &brand,
        [ConfigDocument::new(
            &brand,
            ConfigSource::Global,
            entries
                .iter()
                .map(|(key, value)| (ConfigKey::new(key).unwrap(), value.clone())),
        )
        .unwrap()],
    )
    .unwrap()
}
pub fn put(f: &Fixture, relative: impl AsRef<Path>, body: impl AsRef<[u8]>) {
    let path = f.root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}
// Shared by admission and preparation failure tests.
#[allow(dead_code)]
pub fn assert_no_birth(f: &Fixture) {
    assert!(!f.project.runtime_root().join("knowledge").exists());
}

use super::knowledge::{
    compilation_fingerprint::CompilationFingerprintLimits,
    desired_reconciliation::KnowledgeDesiredReconciliationLimits,
    document_authored_references::DocumentAuthoredReferenceLimits, references::ReferenceLimits,
};
use arrow_array::{Array, RecordBatch, StringArray};
use futures::TryStreamExt;
use graphit_data::{
    knowledge_document_lifecycle::KnowledgeDocumentLifecycleLimits,
    knowledge_document_projection::KnowledgeDocumentProjectionLimits, knowledge_index::*,
    lance_branch_store::BranchSnapshot,
};
use std::{collections::BTreeMap, error::Error, num::NonZeroU32};
pub fn limits() -> KnowledgeDesiredReconciliationLimits {
    let content = KnowledgeIndexContentLimits {
        max_identifier_bytes: n(4096),
    };

    KnowledgeDesiredReconciliationLimits {
        capture: capture_limits(),
        preparation: preparation(),
        fingerprint: CompilationFingerprintLimits {
            max_preimage_bytes: n(65536),
        },
        references: ReferenceLimits {
            max_identifier_bytes: n(4096),
        },
        projection: KnowledgeDocumentProjectionLimits {
            max_documents: n(64),
            max_observations: n(64),
            max_rows: n(128),
            max_field_bytes: n(65536),
            max_text_bytes: n(262144),
        },
        index: KnowledgeDocumentLifecycleLimits {
            read: KnowledgeIndexReadLimits {
                content,
                batch_rows: NonZeroU32::new(1).unwrap(),
            },
            write: KnowledgeIndexWriteLimits { content },
        },
        authored_references: DocumentAuthoredReferenceLimits {
            max_results: n(256),
            max_identifier_bytes: n(4096),
        },
    }
}
pub async fn image(pin: &BranchSnapshot) -> Result<BTreeMap<String, RecordBatch>, Box<dyn Error>> {
    let mut scanner = pin.scan();
    scanner.batch_size(1);
    let mut stream = scanner.try_into_stream().await?;
    let mut rows = BTreeMap::new();
    while let Some(batch) = stream.try_next().await? {
        let slugs = batch
            .column(0)
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap();
        for row in 0..batch.num_rows() {
            rows.insert(slugs.value(row).to_owned(), batch.slice(row, 1));
        }
    }
    Ok(rows)
}
pub fn raw_projection(batch: &RecordBatch) -> &arrow_array::StructArray {
    batch.column(17).as_any().downcast_ref().unwrap()
}
pub fn state(batch: &RecordBatch) -> u8 {
    batch
        .column(16)
        .as_any()
        .downcast_ref::<arrow_array::UInt8Array>()
        .unwrap()
        .value(0)
}
pub fn text(batch: &RecordBatch, column: usize) -> &str {
    batch
        .column(column)
        .as_any()
        .downcast_ref::<StringArray>()
        .unwrap()
        .value(0)
}
pub fn uri(f: &Fixture) -> String {
    f.project
        .runtime_root()
        .join("knowledge/index.lance")
        .to_str()
        .unwrap()
        .to_owned()
}
pub fn active(batch: &RecordBatch) {
    assert_eq!(
        state(batch),
        graphit_data::knowledge_references::KnowledgeDocumentState::Active as u8
    );
    assert_eq!(batch.num_columns(), 18);
}
pub fn incomplete(batch: &RecordBatch) {
    assert!(raw_projection(batch).is_null(0));
}
