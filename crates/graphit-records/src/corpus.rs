//! Record corpora that share the Memory row layout and machinery.
//!
//! Memory and Answers are stored, versioned, indexed and searched by the same code; a `Corpus`
//! names everything that differs between them: the storage module and folder, the permissions,
//! the physical layout label, the lexical index and paths, the embedding recipe and text, the
//! reference kind of its own records and its Git snapshot module. Fenced, automatic and Dream
//! writes are Memory-only.
use crate::{
    answer_store::model::ANSWER_ATTRIBUTES,
    git_records::GitRecordModule,
    memory_store::{
        Memory, MemoryStoreError, RecordExtension, UpdateMemory, WritePolicy, nonblank,
        rows::MemoryLayout,
    },
};
use graphit_auth::Permission;
use graphit_core::module_settings::Module;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Corpus {
    Memory,
    Answer,
}

pub const MEMORY_DOCUMENT_RECIPE: &str = "memory-document-json-v1";
pub const ANSWER_DOCUMENT_RECIPE: &str = "answer-document-json-v1";

const MEMORY_LEXICAL_PATHS: [&str; 12] = [
    "title",
    "body",
    "tags",
    "attributes.classification",
    "memory.title",
    "memory.body",
    "memory.tags",
    "memory.attributes.classification",
    "after.title",
    "after.body",
    "after.tags",
    "after.attributes.classification",
];
const ANSWER_LEXICAL_PATHS: [&str; 9] = [
    "title",
    "body",
    "extension.answer.question",
    "memory.title",
    "memory.body",
    "memory.extension.answer.question",
    "after.title",
    "after.body",
    "after.extension.answer.question",
];

impl Corpus {
    pub const ALL: [Self; 2] = [Self::Memory, Self::Answer];

    /// The module that gates and authorizes this corpus.
    pub const fn module(self) -> Module {
        match self {
            Self::Memory => Module::Memory,
            Self::Answer => Module::Answer,
        }
    }
    /// Storage module name and local folder: `<runtime root>/<dir>/index.lance` and
    /// `corpora/<dir>` remotely.
    pub const fn dir(self) -> &'static str {
        match self {
            Self::Memory => "memory",
            Self::Answer => "answer",
        }
    }
    pub const fn read(self) -> Permission {
        Permission::Read(self.module())
    }
    /// The permission an ordinary write (and embedding indexing) of this corpus needs.
    pub const fn ordinary_write(self) -> Permission {
        match self {
            Self::Memory => Permission::WriteMemory,
            Self::Answer => Permission::MutateModule(Module::Answer),
        }
    }
    /// Ordinary Memory writes need `WriteMemory` and fenced ones `WriteFencedMemory`; Answers
    /// need `MutateModule(Answer)` and have no fenced writes.
    pub(crate) const fn write(self, policy: WritePolicy) -> Result<Permission, MemoryStoreError> {
        match (self, policy) {
            (Self::Memory, WritePolicy::Ordinary) => Ok(Permission::WriteMemory),
            (Self::Memory, WritePolicy::Fenced) => Ok(Permission::WriteFencedMemory),
            (Self::Answer, WritePolicy::Ordinary) => Ok(Permission::MutateModule(Module::Answer)),
            (Self::Answer, WritePolicy::Fenced) => {
                Err(MemoryStoreError::Invalid("fenced Answer write"))
            }
        }
    }
    /// The physical layout label stored in the schema metadata; distinct per corpus so one
    /// corpus's dataset never opens as the other.
    pub(crate) const fn layout_label(self, layout: MemoryLayout) -> &'static str {
        match (self, layout) {
            (Self::Memory, MemoryLayout::Project) => "project-v2-embedding-list",
            (Self::Memory, MemoryLayout::User) => "user-v1-embedding-list",
            (Self::Answer, MemoryLayout::Project) => "answer-project-v1-embedding-list",
            (Self::Answer, MemoryLayout::User) => "answer-user-v1-embedding-list",
        }
    }
    pub const fn fts_index(self) -> &'static str {
        match self {
            Self::Memory => "memory-json-content-v1",
            Self::Answer => "answer-json-content-v1",
        }
    }
    /// JSON payload paths searched lexically: head, creation (`memory.`) and revision (`after.`).
    pub const fn lexical_paths(self) -> &'static [&'static str] {
        match self {
            Self::Memory => &MEMORY_LEXICAL_PATHS,
            Self::Answer => &ANSWER_LEXICAL_PATHS,
        }
    }
    pub const fn recipe(self) -> &'static str {
        match self {
            Self::Memory => MEMORY_DOCUMENT_RECIPE,
            Self::Answer => ANSWER_DOCUMENT_RECIPE,
        }
    }
    pub fn from_recipe(recipe: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|corpus| corpus.recipe() == recipe)
    }
    /// Stream the embedded source tuple as JSON: Memory `(title, body, tags)`, Answer
    /// `(title, question, body)`.
    pub(crate) fn write_embedding_source(
        self,
        memory: &Memory,
        writer: impl std::io::Write,
    ) -> Result<(), MemoryStoreError> {
        match (self, &memory.extension) {
            (Self::Memory, RecordExtension::None) => {
                serde_json::to_writer(writer, &(&memory.title, &memory.body, &memory.tags))?
            }
            (Self::Answer, RecordExtension::Answer(head)) => {
                serde_json::to_writer(writer, &(&memory.title, &head.question, &memory.body))?
            }
            _ => return Err(MemoryStoreError::Invalid("record extension for corpus")),
        }
        Ok(())
    }
    /// The text a model embeds for one record revision.
    pub fn embedding_text(self, memory: &Memory) -> Result<String, MemoryStoreError> {
        let mut text = Vec::new();
        self.write_embedding_source(memory, &mut text)?;
        String::from_utf8(text).map_err(|_| MemoryStoreError::Invalid("embedding text encoding"))
    }
    /// The reference kind code of this corpus's own records; references of this kind resolve
    /// against the same corpus.
    pub const fn self_kind(self) -> &'static str {
        self.dir()
    }
    pub const fn git_module(self) -> GitRecordModule {
        match self {
            Self::Memory => GitRecordModule::Memory,
            Self::Answer => GitRecordModule::Answer,
        }
    }
    /// Record invariants for this corpus: Memory records carry no extension; Answers carry
    /// their head, no tags and the constant Answer attributes.
    pub fn validate(self, memory: &Memory) -> Result<(), MemoryStoreError> {
        match (self, &memory.extension) {
            (Self::Memory, RecordExtension::None) => Ok(()),
            (Self::Answer, RecordExtension::Answer(head)) => {
                nonblank(&head.question)?;
                if !memory.tags.is_empty() || memory.attributes != ANSWER_ATTRIBUTES {
                    return Err(MemoryStoreError::Invalid("Answer attributes"));
                }
                Ok(())
            }
            _ => Err(MemoryStoreError::Invalid("record extension for corpus")),
        }
    }
    /// Update invariants: Memory updates carry no extension or annotation; Answer updates never
    /// change Memory attributes or tags.
    pub fn validate_update(self, update: &UpdateMemory) -> Result<(), MemoryStoreError> {
        match self {
            Self::Memory => {
                if update.extension.is_some() || update.annotation.is_some() {
                    return Err(MemoryStoreError::Invalid("Memory extension or annotation"));
                }
            }
            Self::Answer => {
                if update.classification.is_some()
                    || update.mandatory.is_some()
                    || update.important.is_some()
                    || update.tags.as_ref().is_some_and(|tags| !tags.is_empty())
                    || matches!(update.extension, Some(RecordExtension::None))
                {
                    return Err(MemoryStoreError::Invalid("Answer update fields"));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/corpus/unit.rs"]
mod tests;
