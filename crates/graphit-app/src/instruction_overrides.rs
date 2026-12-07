//! The last successful sync is a local copy of the active Broker's instruction layer.
use crate::source_server::SourcePolicy;
use graphit_auth::{Principal, RoleIssuer};
use graphit_core::{
    local_files::{atomic_replace, read_regular},
    project_paths::{InstallationPaths, ProjectPaths},
};
use graphit_hub::policy::RequestContext;
use graphit_runtime::instructions::{CapturedInstruction, InstructionOrigin};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io, path::Path};

const MAX_BYTES: usize = 512 * 1024;

/// The Broker's `{templates}` body, also the cached layer.
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Templates {
    templates: BTreeMap<String, String>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Cached {
    origin: String,
    templates: Templates,
}

pub(crate) async fn sync(
    issuer: &RoleIssuer,
    caller: &Principal,
    installation: &InstallationPaths,
    allow_loopback_http: bool,
    original: &RequestContext<'_>,
) -> io::Result<serde_json::Value> {
    let Some(origin) = issuer.instruction_broker_origin()? else {
        return Ok(serde_json::json!({"status":"local_provider"}));
    };
    let response = issuer
        .fetch_broker_instructions(caller, original, &origin, MAX_BYTES, allow_loopback_http)
        .await?;
    let (status, templates) = match response {
        Some(bytes) => {
            let templates: Templates = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
            if templates.templates.iter().any(|(name, body)| {
                !graphit_runtime::instructions::valid_instruction_name(name) || body.contains('\0')
            }) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Invalid Broker instruction bundle",
                ));
            }
            ("reconciled", templates)
        }
        None => ("not_supported", Templates::default()),
    };
    original.check()?;
    let count = templates.templates.len();
    let bytes = serde_json::to_vec(&Cached { origin, templates }).map_err(io::Error::other)?;
    let path = installation.global_path(&["broker-agent-instructions.json"])?;
    if !read_regular(&path, MAX_BYTES * 2)?.is_some_and(|(current, _)| *current == bytes) {
        atomic_replace(&path, &bytes, None, original.cancellation())?;
    }
    Ok(serde_json::json!({"status":status,"templates":count}))
}

#[derive(Default)]
pub(crate) struct BrokerInstructions(BTreeMap<String, String>);

impl BrokerInstructions {
    pub(crate) fn load(
        issuer: &RoleIssuer,
        global_root: &Path,
        original: &RequestContext<'_>,
    ) -> io::Result<Self> {
        Self::load_for(issuer.instruction_broker_origin()?, global_root, original)
    }

    /// The cached layer when it belongs to `origin`, the active Broker.
    pub(crate) fn load_for(
        origin: Option<String>,
        global_root: &Path,
        original: &RequestContext<'_>,
    ) -> io::Result<Self> {
        let Some(origin) = origin else {
            return Ok(Self::default());
        };
        let path = global_root.join("broker-agent-instructions.json");
        let Some((bytes, _)) = read_regular(&path, MAX_BYTES * 2)? else {
            return Ok(Self::default());
        };
        // A cache that does not parse is no cache; the next sync replaces it.
        let Ok(cache) = serde_json::from_slice::<Cached>(&bytes) else {
            return Ok(Self::default());
        };
        original.check()?;
        if cache.templates.templates.is_empty() || origin != cache.origin {
            return Ok(Self::default());
        }
        Ok(Self(cache.templates.templates))
    }

    pub(crate) fn candidates<'a>(
        &'a self,
        defaults: &'a [CapturedInstruction<'a>],
    ) -> impl Iterator<Item = CapturedInstruction<'a>> {
        defaults.iter().filter_map(|template| {
            self.0
                .get(template.name)
                .map(|markdown| CapturedInstruction {
                    name: template.name,
                    origin: InstructionOrigin::Broker,
                    markdown,
                })
        })
    }
}

/// Reuse the ordinary local instruction locations for policy and Coordinator templates.
pub(crate) fn local_candidates(
    defaults: &[CapturedInstruction<'_>],
    global_root: &Path,
    project: Option<&ProjectPaths>,
    original: &RequestContext<'_>,
) -> io::Result<Vec<crate::managed_roles::TemplateObservation>> {
    let mut observations = Vec::new();
    let roots = project
        .map(|paths| {
            (
                paths.root(),
                Path::new(paths.brand().directory()).join("rules"),
                InstructionOrigin::Project,
            )
        })
        .into_iter()
        .chain(std::iter::once((
            global_root,
            "rules".into(),
            InstructionOrigin::Global,
        )));
    for (root, prefix, origin) in roots {
        original.check()?;
        if !graphit_core::local_files::directory_exists(&root.join(&prefix))? {
            continue;
        }
        for template in defaults {
            observations.push(crate::managed_roles::capture_template(
                root,
                &prefix.join(template.name),
                origin,
                original,
            )?);
        }
    }
    Ok(observations)
}

pub(crate) struct InstructionSources<'a> {
    broker: BrokerInstructions,
    global_root: &'a Path,
    project: Option<&'a ProjectPaths>,
}

impl<'a> InstructionSources<'a> {
    pub(crate) fn capture(
        issuer: &RoleIssuer,
        policy: &'a SourcePolicy,
        project: Option<&'a ProjectPaths>,
        original: &RequestContext<'_>,
    ) -> io::Result<Self> {
        Self::capture_at(issuer, policy.installation.root(), project, original)
    }

    pub(crate) fn capture_project(
        issuer: &RoleIssuer,
        project: &'a ProjectPaths,
        original: &RequestContext<'_>,
    ) -> io::Result<Self> {
        Self::capture_at(issuer, project.global_root(), Some(project), original)
    }

    pub(crate) fn capture_at(
        issuer: &RoleIssuer,
        global_root: &'a Path,
        project: Option<&'a ProjectPaths>,
        original: &RequestContext<'_>,
    ) -> io::Result<Self> {
        Ok(Self {
            broker: BrokerInstructions::load(issuer, global_root, original)?,
            global_root,
            project,
        })
    }

    /// Without a daemon: the Broker layer of `origin` (see [`graphit_auth::broker_origin`]).
    pub(crate) fn capture_for(
        origin: Option<String>,
        project: &'a ProjectPaths,
        original: &RequestContext<'_>,
    ) -> io::Result<Self> {
        Ok(Self {
            broker: BrokerInstructions::load_for(origin, project.global_root(), original)?,
            global_root: project.global_root(),
            project: Some(project),
        })
    }

    pub(crate) fn render(
        &self,
        entry: &str,
        defaults: &[CapturedInstruction<'_>],
        variables: &[graphit_runtime::instructions::InstructionVariable<'_>],
        limits: graphit_runtime::instructions::InstructionLimits,
        original: &RequestContext<'_>,
    ) -> Result<
        graphit_runtime::instructions::RenderedInstruction,
        graphit_runtime::instructions::InstructionError,
    > {
        use graphit_runtime::instructions::{InstructionError, render_instruction};
        let local = local_candidates(defaults, self.global_root, self.project, original)
            .map_err(InstructionError::Request)?;
        let candidates = defaults
            .iter()
            .map(|template| CapturedInstruction {
                name: template.name,
                origin: template.origin,
                markdown: template.markdown,
            })
            .chain(self.broker.candidates(defaults))
            .chain(local.iter().filter_map(|item| {
                Some(CapturedInstruction {
                    name: &item.name,
                    origin: item.origin,
                    markdown: item.body.as_deref()?,
                })
            }))
            .collect::<Vec<_>>();
        let value = render_instruction(entry, &candidates, variables, limits, original.snapshot())?;
        original.check().map_err(InstructionError::Request)?;
        Ok(value)
    }
}
