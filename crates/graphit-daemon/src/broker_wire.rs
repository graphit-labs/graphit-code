//! graphit-code's own view of the Broker Now snapshot DATA. The Broker keeps its
//! own copy of these types; the JSON shape is the contract, not shared code.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NowSectionAvailability {
    Available,
    NoCorpus,
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NowSectionErrorCode {
    Forbidden,
    Unavailable,
    InvalidData,
    LimitExceeded,
    CountsUnavailable,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NowTaskData {
    pub id: String,
    pub session_id: String,
    pub title: String,
    pub owner: String,
    pub lease_expires_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NowSessionData {
    pub id: String,
    pub title: String,
    pub owner: String,
    pub lease_expires_at: String,
    pub updated_at: String,
    pub completed_tasks: u64,
    pub total_tasks: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NowMemoryData {
    pub id: String,
    pub title: String,
    pub updated_by: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NowKnowledgeData {
    pub slug: String,
    pub title: String,
    pub updated_at: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NowSectionData<T> {
    pub availability: NowSectionAvailability,
    pub items: Vec<T>,
    pub total: Option<u64>,
    pub has_more: Option<bool>,
    pub error: Option<NowSectionErrorCode>,
}

impl<T> NowSectionData<T> {
    /// Availability, counts and error agree; a section never lists more than 20 rows.
    fn valid(&self) -> bool {
        const SAFE_COUNT_MAX: u64 = (1 << 53) - 1;
        let shown = self.items.len() as u64;
        match self.availability {
            NowSectionAvailability::Available => self.total.is_some_and(|total| {
                total <= SAFE_COUNT_MAX
                    && shown == total.min(20)
                    && self.has_more == Some(total > shown)
                    && self.error.is_none()
            }),
            NowSectionAvailability::NoCorpus => {
                shown == 0
                    && self.total == Some(0)
                    && self.has_more == Some(false)
                    && self.error.is_none()
            }
            NowSectionAvailability::Failed => {
                shown == 0
                    && self.total.is_none()
                    && self.has_more.is_none()
                    && self.error.is_some()
            }
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NowSectionsData {
    pub tasks: NowSectionData<NowTaskData>,
    pub sessions: NowSectionData<NowSessionData>,
    pub memories: NowSectionData<NowMemoryData>,
    pub knowledge: NowSectionData<NowKnowledgeData>,
}

/// One instance's Now DATA as the Broker relays it.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NowSnapshotData {
    pub project_id: String,
    pub generated_at: String,
    pub sections: NowSectionsData,
}

impl NowSnapshotData {
    pub fn valid(&self) -> bool {
        let sections = &self.sections;
        sections.tasks.valid()
            && sections.sessions.valid()
            && sections.memories.valid()
            && sections.knowledge.valid()
    }
}
