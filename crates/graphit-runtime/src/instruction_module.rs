//! The modules that carry agent instructions: one mandate and one skill each.
use graphit_core::module_settings::Module;
use serde::Deserialize;

/// A module with its own mandate and skill. The mesh has no module setting of its
/// own: its tools, mandate and skill follow the AST module.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstructionModule {
    Task,
    Memory,
    Ast,
    Hub,
    Knowledge,
    Mesh,
}
impl InstructionModule {
    pub const ALL: [Self; 6] = [
        Self::Task,
        Self::Memory,
        Self::Ast,
        Self::Hub,
        Self::Knowledge,
        Self::Mesh,
    ];
    pub const fn name(self) -> &'static str {
        match self {
            Self::Task => "task",
            Self::Memory => "memory",
            Self::Ast => "ast",
            Self::Hub => "hub",
            Self::Knowledge => "knowledge",
            Self::Mesh => "mesh",
        }
    }
    /// The module whose setting and read permission govern this one.
    pub const fn gate(self) -> Module {
        match self {
            Self::Task => Module::Task,
            Self::Memory => Module::Memory,
            Self::Ast | Self::Mesh => Module::Ast,
            Self::Hub => Module::Hub,
            Self::Knowledge => Module::Knowledge,
        }
    }
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|module| module.name() == name)
    }
}
