//! How much of a module's corpus has vectors in the active embedding space.
//!
//! Vectors carry the identity of the space that made them. After a provider or
//! space change, the background services re-embed every document whose vectors
//! are in another space; until they finish, semantic search covers only the
//! embedded part and reports it as `partial`.
use serde::{Serialize, Serializer, ser::SerializeStruct};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct EmbeddingCoverage {
    /// Documents whose vectors are in the active space.
    pub embedded: u64,
    /// Documents that semantic search could cover.
    pub total: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverageState {
    /// Every document has a vector in the active space (or there are none).
    Complete,
    /// Some documents are still waiting for (re-)embedding.
    Partial,
    /// No document has a vector in the active space yet.
    None,
}

impl EmbeddingCoverage {
    pub fn new(embedded: u64, total: u64) -> Self {
        Self {
            embedded: embedded.min(total),
            total,
        }
    }
    pub fn state(&self) -> CoverageState {
        if self.embedded >= self.total {
            CoverageState::Complete
        } else if self.embedded == 0 {
            CoverageState::None
        } else {
            CoverageState::Partial
        }
    }
    /// Whether semantic search over this corpus misses documents.
    pub fn incomplete(&self) -> bool {
        self.state() != CoverageState::Complete
    }
    pub fn merge(self, other: Self) -> Self {
        Self::new(
            self.embedded.saturating_add(other.embedded),
            self.total.saturating_add(other.total),
        )
    }
}

impl Serialize for EmbeddingCoverage {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut value = serializer.serialize_struct("EmbeddingCoverage", 3)?;
        value.serialize_field("state", &self.state())?;
        value.serialize_field("embedded", &self.embedded)?;
        value.serialize_field("total", &self.total)?;
        value.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_states_follow_the_counts() {
        assert_eq!(
            EmbeddingCoverage::new(0, 0).state(),
            CoverageState::Complete
        );
        assert_eq!(
            EmbeddingCoverage::new(3, 3).state(),
            CoverageState::Complete
        );
        assert_eq!(EmbeddingCoverage::new(1, 3).state(), CoverageState::Partial);
        assert_eq!(EmbeddingCoverage::new(0, 3).state(), CoverageState::None);
        assert_eq!(EmbeddingCoverage::new(5, 3).embedded, 3);
        assert_eq!(
            serde_json::to_value(EmbeddingCoverage::new(1, 3)).unwrap(),
            serde_json::json!({"state":"partial","embedded":1,"total":3})
        );
    }
}
