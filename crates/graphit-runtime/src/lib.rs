//! Bounded native context codecs. Encoding grants no authority and does not
//! establish that a host executed a hook or delivered its output to the model.
mod instruction_module;
mod output;
mod roles;
pub use instruction_module::InstructionModule;
pub use output::{
    EncodedOutput, HookEvent, OutputContext, OutputError, OutputLimits, OutputMessage, encode,
};
pub use roles::{ManagedRole, RoleError, StaticRole, compose_role};

pub mod instructions;
pub mod policy_instructions;
pub mod skill_instructions;

pub mod role_instructions;

/// Agent tool names, without the brand prefix, that templates may name as
/// `{{ mcp_tool_<name> }}`. graphit-app's catalogue test keeps this list equal to its entries.
pub const AGENT_TOOLS: [&str; 34] = [
    "search",
    "ast_search",
    "ast_query",
    "ast_schema",
    "ast_source",
    "ast_neighborhood",
    "ast_reach",
    "mesh",
    "mesh_save",
    "mesh_delete",
    "knowledge_search",
    "knowledge_get",
    "knowledge_list",
    "memory_search",
    "memory_get",
    "memory_save",
    "memory_delete",
    "dream_apply",
    "answer_search",
    "answer_get",
    "answer_save",
    "answer_delete",
    "answer_share",
    "task_find",
    "task_get",
    "task_save",
    "task_note",
    "hub_search",
    "hub_read",
    "hub_install",
    "projects",
    "references",
    "module_skill",
    "git",
];
