//! Public App producers; shared CLI routing belongs to the application owner.
// Answer reads nest Lance (DataFusion) futures deeply enough that proving them `Send` in the
// unit tests exceeds the default trait recursion limit, as the integration tests already do.
#![recursion_limit = "256"]

// Reclaim freed pages after background jobs, including native malloc/new users.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

pub(crate) mod agent_catalog;
mod agent_service;
mod ai_keys;
mod answer_refine;
pub mod ast_export_entry;
mod ast_parser_resources;
mod ast_profile_loader;
pub mod ast_semantic;
pub mod ast_source;
mod ast_symbol;
pub mod auth_cli;
pub mod auth_entry;
pub mod browser_auth;
pub mod cli_catalog;
pub mod cli_cursor;
pub mod compiled_skills;
pub mod config_entry;
pub mod daemon_control;
pub mod daemon_launcher;
mod embedding_metadata;
pub mod embedding_service;
mod feature_prompts;
mod foreground_answers;
mod foreground_ast_sources;
mod foreground_dream;
mod foreground_knowledge;
mod foreground_knowledge_sources;
mod foreground_memory;
pub mod foreground_memory_jobs;
mod foreground_now;
pub mod foreground_project_control;
mod foreground_record_references;
pub mod foreground_source;
mod foreground_task_embeddings;
mod foreground_task_references;
mod foreground_tasks;
mod foreground_ui;
mod foreground_user_memory;
pub mod git_hook_commands;
pub mod git_records;
pub mod global_install;
pub mod graph_server;
pub mod hook_run;
pub(crate) mod host_install;
mod index_control;
pub mod index_entry;
pub mod indexing_worker;
mod instruction_overrides;
mod knowledge_catalogue;
pub mod knowledge_export;
pub mod knowledge_export_entry;
mod knowledge_id;
pub mod knowledge_live;
mod knowledge_log;
pub mod knowledge_package_export;
pub mod knowledge_retirement;
pub mod knowledge_semantic;
pub mod knowledge_source;
mod live_agent_ast;
mod live_agent_catalog;
mod live_agent_contexts;
mod live_agent_preparation;
mod live_agent_read;
mod live_agent_tools;
mod live_answers;
mod live_local;
mod live_project_selections;
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
pub mod local_file_install;
pub mod local_model_downloads;
pub mod managed_role_run;
pub mod managed_roles;
pub(crate) mod mcp_output;
pub mod mcp_server;
pub mod mcp_source;
pub mod memory_index_entry;
pub(crate) mod mesh_local;
pub mod model_provision;
pub mod models;
pub mod project_coordinator_install;
pub mod project_forget;
pub(crate) mod project_graph;
pub mod project_hook_context;
pub mod project_hook_install;
mod project_hooks;
pub mod project_retirement;
mod reference_explorer;
mod required_artifacts;
mod search_rerank;
pub mod self_update;
pub mod self_update_release;
pub mod service_entry;
pub mod session_hook_entry;
pub mod source_entry;
pub mod source_server;
pub mod sync_entry;
pub mod task_server;
#[cfg(target_os = "linux")]
pub mod tray_entry;
pub mod ui_entry;
mod unified_search;
mod usage;

pub mod admin_auth;
pub mod auth_active;

#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
pub(crate) mod authored_resources;
pub(crate) mod file_publication;
mod hub_project_metadata;
pub mod hub_publish;
pub(crate) mod hub_snapshots;
pub(crate) mod hub_unpublish;
pub mod native_hub_install;
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
pub(crate) mod native_publication;
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
pub(crate) mod native_storage_credentials;
pub(crate) mod received_native;
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
pub(crate) mod record_storage;
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
pub mod remote_file_install;
pub mod remote_hub_catalog;
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
pub(crate) mod remote_native_mount;

pub mod native_install;
pub mod native_install_client;
pub mod native_install_entry;
pub mod native_install_http;

pub mod now_entry;
pub mod now_renderer;
pub mod now_transport;

pub mod role_proxy;
pub mod role_tool_server;

#[cfg(all(test, target_os = "linux"))]
#[path = "../tests/support/dream_peer.rs"]
pub(crate) mod test_dream_peer;

pub mod cli_output;
#[cfg(test)]
#[path = "../../graphit-ai/tests/support/rerank_http.rs"]
mod rerank_test_http;

/// `ast.scip.<family>.command` for every SCIP family: the local SCIP commands, which the
/// daemon reads from the environment like its other settings.
pub fn scip_command_keys() -> impl Iterator<Item = std::io::Result<graphit_core::config::ConfigKey>>
{
    foreground_ast_sources::scip::ScipFamily::ALL
        .into_iter()
        .map(foreground_ast_sources::scip::ScipFamily::command_key)
}
