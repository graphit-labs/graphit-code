//! Ownership: an installation stays while any owner is left (the engineer, the Broker, an
//! installed power), and a removal is refused while an installed power lists it.
use super::*;
use graphit_core::{
    artifact_store::{ArtifactMode, CopyPolicy, PublicationScope},
    brand::Brand,
    config::ConfigSnapshot,
    file_lock::Cancellation,
    project_identity::{ProjectId, ProjectIdentityStore, ProjectMetadata},
    project_paths::InstallationPaths,
};
use graphit_fs::NodeKind;
use graphit_hub::{
    ArtifactId, ConcreteVersion, RemoteFileOrigin,
    policy::HubResourcePolicy,
    registry::{HubRegistry, Installation, InstalledArtifact, InstalledPayload},
};
use std::time::Duration;

const PRODUCER: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";

struct Fixture {
    _temp: tempfile::TempDir,
    installation: InstallationPaths,
    project: ProjectPaths,
    registry: HubRegistry,
    slot: PublicationSlot,
    policy: HubResourcePolicy,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let brand = Brand::default();
        let installation = InstallationPaths::resolve(
            brand.clone(),
            temp.path(),
            None,
            Some(&temp.path().join("installation")),
        )
        .unwrap();
        let root = temp.path().join("project");
        std::fs::create_dir_all(root.join(brand.directory())).unwrap();
        let project = ProjectPaths::at(root, &installation).unwrap();
        let identity = ProjectIdentityStore::at(&project)
            .writer(Duration::from_secs(5), &Cancellation::default())
            .unwrap()
            .ensure(&ProjectMetadata::new("powers").unwrap())
            .unwrap();
        let policy = HubResourcePolicy::resolve(
            &ConfigSnapshot::new(
                &brand,
                [HubResourcePolicy::distribution_defaults(&brand).unwrap()],
            )
            .unwrap(),
        )
        .unwrap();
        let registry = HubRegistry::project(&project, &identity, policy.hub()).unwrap();
        let slot = PublicationScope::project(&project, identity.id())
            .unwrap()
            .publication_slot();
        Self {
            _temp: temp,
            installation,
            project,
            registry,
            slot,
            policy,
        }
    }
    fn producer() -> ProjectId {
        PRODUCER.parse().unwrap()
    }
    fn source(&self, kind: ArtifactType, id: &str) -> SourceRef {
        let limits = self.policy.projection();
        SourceRef::hub_cache(
            &self.installation,
            Self::producer(),
            kind,
            ArtifactId::new(id, limits).unwrap(),
            None,
            ConcreteVersion::new("1.0.0", limits).unwrap(),
            limits,
        )
        .unwrap()
        .with_remote_file_origin(
            RemoteFileOrigin::Broker {
                provider: "company".into(),
            },
            [7; 32],
            limits,
        )
        .unwrap()
    }
    /// A power installed for Codex.
    fn power(&self, id: &str) -> Owner {
        let source = self.source(ArtifactType::Power, id);
        let entry = InstalledArtifact {
            consumer: PublicationSlot::Scope,
            artifact_type: ArtifactType::Power,
            id: source.id().clone(),
            installations: vec![Installation {
                target: InstallationTarget::NativeBinding {
                    binding: NativeBinding::Codex,
                },
                original_source: source.clone(),
                display: None,
                alias: None,
                entry_name: None,
                backend: InstalledBackend::Native,
                payload: InstalledPayload::Original,
                owners: Owners::direct(),
            }],
        };
        self.put(entry);
        owner(&source, NativeBinding::Codex)
    }
    /// A hook installed in the checkout with these owners.
    fn hook(&self, id: &str, owners: Owners) {
        let source = self.source(ArtifactType::Hook, id);
        let name = source.id().basename().to_owned();
        let entry = InstalledArtifact {
            consumer: self.slot.clone(),
            artifact_type: ArtifactType::Hook,
            id: source.id().clone(),
            installations: vec![Installation {
                target: InstallationTarget::Checkout,
                original_source: source,
                display: None,
                alias: None,
                entry_name: None,
                backend: InstalledBackend::Physical {
                    mode: ArtifactMode::Copy(CopyPolicy::FollowLinks),
                    node_kind: NodeKind::File,
                    destination: NativePath::new(
                        self.project
                            .root()
                            .join(self.project.brand().directory())
                            .join("hooks")
                            .join(&name),
                    )
                    .unwrap(),
                    name,
                },
                payload: InstalledPayload::Original,
                owners,
            }],
        };
        self.put(entry);
    }
    fn put(&self, entry: InstalledArtifact) {
        self.registry
            .writer(Duration::from_secs(30), &Cancellation::default())
            .unwrap()
            .put_metadata(entry)
            .unwrap();
    }
    fn uninstall_power(&self, id: &str) {
        self.registry
            .writer(Duration::from_secs(30), &Cancellation::default())
            .unwrap()
            .remove_target(
                &PublicationSlot::Scope,
                &InstallationTarget::NativeBinding {
                    binding: NativeBinding::Codex,
                }
                .key(ArtifactType::Power, id)
                .unwrap(),
            )
            .unwrap();
    }
    fn document(&self) -> HubDocument {
        self.registry.load().unwrap()
    }
    fn owners(&self, id: &str) -> Owners {
        self.document()
            .get_for_consumer(&self.slot, ArtifactType::Hook, id)
            .unwrap()
            .installations[0]
            .owners
            .clone()
    }
    /// What dropping `owner` plans for each hook, by id: `Some(rest)` keeps it.
    fn release(&self, owner: &Owner, keep: &[&str]) -> Vec<(String, Option<Owners>)> {
        releases(&self.document(), &self.slot, owner, &|_, _, id| {
            keep.contains(&id)
        })
        .into_iter()
        .map(|release| (release.id, release.rest))
        .collect()
    }
}

fn owners(list: &[Owner]) -> Owners {
    let mut owners = Owners::of(list[0].clone());
    for owner in &list[1..] {
        owners.insert(owner.clone());
    }
    owners
}

#[test]
fn a_member_shared_by_two_powers_stays_while_either_is_installed() {
    let f = Fixture::new();
    let one = f.power("team/one");
    let two = f.power("team/two");
    f.hook(
        "team/lint.pre-commit.sh",
        owners(&[one.clone(), two.clone()]),
    );
    f.hook("team/only-one.pre-commit.sh", Owners::of(one.clone()));

    // Removing one is refused while a power lists it.
    let needed = needed_by(&f.document(), &f.owners("team/lint.pre-commit.sh")).unwrap();
    assert!(needed == one || needed == two);
    // Removing power one keeps the shared member for power two and removes its own member.
    assert_eq!(
        f.release(&one, &[]),
        [
            (
                "team/lint.pre-commit.sh".to_owned(),
                Some(Owners::of(two.clone()))
            ),
            ("team/only-one.pre-commit.sh".to_owned(), None),
        ]
    );
    f.uninstall_power("team/one");
    assert_eq!(
        needed_by(&f.document(), &f.owners("team/lint.pre-commit.sh")),
        Some(two.clone())
    );
    f.uninstall_power("team/two");
    // A power that is gone protects nothing, even when its owner entry is still recorded.
    assert_eq!(
        needed_by(&f.document(), &f.owners("team/lint.pre-commit.sh")),
        None
    );
}

#[test]
fn a_member_also_installed_directly_or_required_by_the_broker_outlives_its_power() {
    let f = Fixture::new();
    let power = f.power("team/kit");
    f.hook(
        "team/direct.pre-commit.sh",
        owners(&[Owner::Direct, power.clone()]),
    );
    f.hook(
        "team/required.pre-push.sh",
        owners(&[Owner::Broker, power.clone()]),
    );

    // Direct removal is refused while the power is installed, though the engineer installed it.
    assert_eq!(
        needed_by(&f.document(), &f.owners("team/direct.pre-commit.sh")),
        Some(power.clone())
    );
    // Removing the power keeps both, with their other owners.
    assert_eq!(
        f.release(&power, &[]),
        [
            (
                "team/direct.pre-commit.sh".to_owned(),
                Some(Owners::direct())
            ),
            (
                "team/required.pre-push.sh".to_owned(),
                Some(Owners::of(Owner::Broker))
            ),
        ]
    );
    // When the Broker stops requiring it, it stays as the engineer's; it is never removed.
    assert_eq!(
        super::super::required::unprotected(&owners(&[Owner::Broker, power.clone()])),
        Owners::of(power.clone())
    );
    assert_eq!(
        super::super::required::unprotected(&Owners::of(Owner::Broker)),
        Owners::direct()
    );
}

#[test]
fn a_power_update_releases_only_the_members_it_dropped_and_nothing_still_needed() {
    let f = Fixture::new();
    let kit = f.power("team/kit");
    let other = f.power("team/other");
    f.hook("team/kept.pre-commit.sh", Owners::of(kit.clone()));
    f.hook("team/dropped.pre-commit.sh", Owners::of(kit.clone()));
    f.hook(
        "team/dropped-shared.pre-push.sh",
        owners(&[kit.clone(), other.clone()]),
    );
    f.hook("team/unrelated.pre-push.sh", Owners::direct());

    // The new version still lists `kept`: only the two dropped members are released, and the
    // one another power lists stays for it.
    assert_eq!(
        f.release(&kit, &["team/kept.pre-commit.sh"]),
        [
            (
                "team/dropped-shared.pre-push.sh".to_owned(),
                Some(Owners::of(other))
            ),
            ("team/dropped.pre-commit.sh".to_owned(), None),
        ]
    );
}

#[test]
fn owners_are_recorded_in_the_registry() {
    let f = Fixture::new();
    let kit = f.power("team/kit");
    f.hook("team/a.pre-commit.sh", Owners::of(kit.clone()));
    let mut writer = f
        .registry
        .writer(Duration::from_secs(30), &Cancellation::default())
        .unwrap();
    writer
        .set_owners(
            &f.slot,
            ArtifactType::Hook,
            "team/a.pre-commit.sh",
            InstallationTarget::Checkout,
            owners(&[Owner::Direct, kit.clone()]),
        )
        .unwrap();
    drop(writer);
    let recorded = serde_json::to_value(f.owners("team/a.pre-commit.sh")).unwrap();
    assert_eq!(
        recorded,
        json!([{"kind":"direct"},{"kind":"power","producer":PRODUCER,"id":"team/kit","binding":"codex"}])
    );
}
