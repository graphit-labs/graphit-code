//! Task dependency readiness over immutable borrowed facts.
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fmt};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Open,
    InProgress,
    Completed,
    Cancelled,
}
pub struct TaskFact<'a> {
    pub id: &'a str,
    pub session_id: &'a str,
    pub parent_id: Option<&'a str>,
    pub status: TaskStatus,
    pub dependencies: &'a [&'a str],
}
/// Errors contain no record bodies or identifiers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GateError {
    InvalidFacts,
    MissingTask,
}
impl fmt::Display for GateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidFacts => "invalid task links: missing, duplicate, cyclic or cross-session",
            Self::MissingTask => "task absent from the task graph",
        })
    }
}
impl std::error::Error for GateError {}

/// A validated, acyclic task graph (dependency and parent edges).
pub struct GateGraph<'a> {
    facts: &'a [TaskFact<'a>],
    index: HashMap<&'a str, usize>,
}

fn identifier(id: &str) -> Result<(), GateError> {
    if id.is_empty() || id.trim() != id {
        Err(GateError::InvalidFacts)
    } else {
        Ok(())
    }
}

impl<'a> GateGraph<'a> {
    /// Rejects missing targets, self/duplicate edges, cross-session parents and cycles.
    pub fn new(facts: &'a [TaskFact<'a>]) -> Result<Self, GateError> {
        let mut index = HashMap::with_capacity(facts.len());
        for (ordinal, fact) in facts.iter().enumerate() {
            for id in [Some(fact.id), Some(fact.session_id), fact.parent_id]
                .into_iter()
                .flatten()
                .chain(fact.dependencies.iter().copied())
            {
                identifier(id)?;
            }
            if index.insert(fact.id, ordinal).is_some() {
                return Err(GateError::InvalidFacts);
            }
        }
        let mut dependents = vec![Vec::new(); facts.len()];
        let mut remaining = vec![0usize; facts.len()];
        let mut seen = vec![usize::MAX; facts.len()];
        for (ordinal, fact) in facts.iter().enumerate() {
            for dependency in fact.dependencies {
                let source = *index.get(dependency).ok_or(GateError::InvalidFacts)?;
                if source == ordinal || seen[source] == ordinal {
                    return Err(GateError::InvalidFacts);
                }
                seen[source] = ordinal;
                dependents[source].push(ordinal);
                remaining[ordinal] += 1;
            }
            if let Some(parent) = fact.parent_id {
                let target = *index.get(parent).ok_or(GateError::InvalidFacts)?;
                if target == ordinal || fact.session_id != facts[target].session_id {
                    return Err(GateError::InvalidFacts);
                }
                dependents[ordinal].push(target);
                remaining[target] += 1;
            }
        }
        let mut queue: Vec<usize> = remaining
            .iter()
            .enumerate()
            .filter_map(|(ordinal, &count)| (count == 0).then_some(ordinal))
            .collect();
        let mut cursor = 0;
        while cursor < queue.len() {
            let ordinal = queue[cursor];
            cursor += 1;
            for &target in &dependents[ordinal] {
                remaining[target] -= 1;
                if remaining[target] == 0 {
                    queue.push(target);
                }
            }
        }
        if cursor != facts.len() {
            return Err(GateError::InvalidFacts);
        }
        Ok(Self { facts, index })
    }
    /// An open task is ready when every dependency is completed.
    pub fn ready(&self, id: &str) -> Result<bool, GateError> {
        identifier(id)?;
        let ordinal = *self.index.get(id).ok_or(GateError::MissingTask)?;
        let fact = &self.facts[ordinal];
        Ok(fact.status == TaskStatus::Open
            && fact.dependencies.iter().all(|dependency| {
                self.facts[self.index[dependency]].status == TaskStatus::Completed
            }))
    }
}
