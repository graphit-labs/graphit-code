//! Index observations and rescan requests (CLI-only `/admin/mcp` operations).
use crate::cli_catalog::{Call, Mount, Project};
use clap::{Args, Subcommand};
use serde_json::{Map, json};

#[derive(Args)]
pub struct Arguments {
    #[command(subcommand)]
    pub command: Command,
}
#[derive(Args)]
pub struct Run {
    /// Wait up to this many milliseconds; 0 returns after acceptance. A timeout exits 3.
    #[arg(long, value_name = "MILLISECONDS", default_value = "0")]
    wait_ms: u64,
    /// Request this module; the project is processed as a whole.
    #[arg(long, value_enum)]
    module: Option<Module>,
    #[command(flatten)]
    project: Project,
}
#[derive(Clone, Copy, clap::ValueEnum, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Module {
    Ast,
    Knowledge,
}
#[derive(Subcommand)]
pub enum Command {
    /// Show index availability, phases, last completion and errors.
    Status(Project),
    /// Request a project rescan; acceptance does not mean indexing is complete.
    Run(Run),
}
impl Command {
    /// `{input, project?}`; the caller turns the resolved project into the record selection.
    pub fn call(&self) -> Call {
        let (tool, input, project) = match self {
            Self::Status(project) => ("index_status", json!({}), project),
            Self::Run(run) => (
                "index_run",
                json!({"wait_ms":run.wait_ms,"module":run.module}),
                &run.project,
            ),
        };
        let mut args = Map::from_iter([("input".into(), input)]);
        if let Some(project) = &project.project {
            args.insert("project".into(), project.clone().into());
        }
        Call {
            mount: Mount::Admin,
            tool,
            args,
            scoped: true,
        }
    }
}
