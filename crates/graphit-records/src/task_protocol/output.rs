use crate::{gates::TaskStatus, task_schedule::TaskSchedule, task_spec::TaskId, task_store::*};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Progress {
    pub summary: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub next_step: String,
    pub at: u64,
}
impl From<&crate::task_store::Progress> for Progress {
    fn from(p: &crate::task_store::Progress) -> Self {
        Self {
            summary: p.summary.clone(),
            next_step: p.next_step.clone(),
            at: p.observation.observed_at,
        }
    }
}
#[derive(Debug, Serialize)]
pub struct Comment {
    pub id: TaskCommentId,
    pub kind: TaskCommentKind,
    pub body: String,
    pub actor: String,
    pub at: u64,
}
#[derive(Debug, Serialize)]
pub struct TaskView {
    pub id: TaskId,
    pub session_id: SessionId,
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub task_type: String,
    pub priority: u8,
    pub status: TaskStatus,
    pub ready: bool,
    pub flagged: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<TaskId>,
    pub depends_on: Vec<TaskId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule: Option<TaskSchedule>,
    pub acceptance: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
    pub references: Vec<TaskReference>,
    pub revision: u64,
    pub created_at: u64,
    pub updated_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history: Option<Vec<HistoryEntry>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comments: Option<Vec<Comment>>,
}
#[derive(Debug, Serialize)]
pub struct SessionView {
    pub id: SessionId,
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub strategy: String,
    pub status: TaskStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
    pub references: Vec<TaskReference>,
    pub revision: u64,
    pub created_at: u64,
    pub updated_at: u64,
    pub tasks: Vec<TaskSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history: Option<Vec<HistoryEntry>>,
}
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecordView {
    Task(Box<TaskView>),
    Session(Box<SessionView>),
}
impl From<RecordRead> for RecordView {
    fn from(read: RecordRead) -> Self {
        match read {
            RecordRead::Task(read) => {
                let TaskRead {
                    task,
                    ready,
                    history,
                    comments,
                } = *read;
                let spec = &task.specification;
                Self::Task(Box::new(TaskView {
                    id: spec.id,
                    session_id: task.session_id,
                    title: spec.title.clone(),
                    description: spec.description.clone(),
                    task_type: spec.task_type.clone(),
                    priority: spec.priority,
                    status: task.status,
                    ready,
                    flagged: task.flagged,
                    owner: task.ownership.owner.clone(),
                    parent_id: task.parent_id,
                    depends_on: task.depends_on.clone(),
                    schedule: spec.schedule,
                    acceptance: spec.acceptance().map(str::to_owned).collect(),
                    commit: task.commit.clone(),
                    progress: task.progress.as_ref().map(Into::into),
                    references: task.references.clone(),
                    revision: spec.revision,
                    created_at: task.created_at,
                    updated_at: task.updated_at,
                    history,
                    comments: comments.map(|comments| {
                        comments
                            .into_iter()
                            .map(|c| Comment {
                                id: c.id,
                                kind: c.kind,
                                body: c.body,
                                actor: c.actor,
                                at: c.at,
                            })
                            .collect()
                    }),
                }))
            }
            RecordRead::Session(read) => {
                let SessionRead {
                    session,
                    tasks,
                    history,
                } = *read;
                Self::Session(Box::new(SessionView {
                    id: session.id,
                    title: session.input.title,
                    description: session.input.description,
                    strategy: session.input.strategy,
                    status: session.status,
                    owner: session.ownership.owner,
                    progress: session.progress.as_ref().map(Into::into),
                    references: session.references,
                    revision: session.revision,
                    created_at: session.created_at,
                    updated_at: session.updated_at,
                    tasks,
                    history,
                }))
            }
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FindItem {
    Task {
        #[serde(flatten)]
        task: TaskSummary,
        #[serde(skip_serializing_if = "Option::is_none")]
        score: Option<f32>,
    },
    Session(SessionHead),
}
#[derive(Debug, Serialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// Semantic and hybrid finds: how many Task documents have a vector in the query's space.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub semantic: Option<graphit_core::embedding_coverage::EmbeddingCoverage>,
}
fn cursor_text<T: Serialize>(cursor: Option<T>) -> Option<String> {
    cursor.and_then(|c| match serde_json::to_value(c) {
        Ok(serde_json::Value::String(text)) => Some(text),
        _ => None,
    })
}
impl From<CataloguePage> for Page<FindItem> {
    fn from(page: CataloguePage) -> Self {
        Self {
            items: page
                .results
                .into_iter()
                .map(|task| FindItem::Task { task, score: None })
                .collect(),
            cursor: cursor_text(page.next_cursor),
            semantic: None,
        }
    }
}
impl From<TaskLexicalSearchRead> for Page<FindItem> {
    fn from(read: TaskLexicalSearchRead) -> Self {
        match read {
            TaskLexicalSearchRead::NoCorpus | TaskLexicalSearchRead::PublishedEmpty { .. } => {
                Self {
                    items: vec![],
                    cursor: None,
                    semantic: None,
                }
            }
            TaskLexicalSearchRead::Published {
                results,
                next_cursor,
                ..
            } => Self {
                items: results
                    .into_iter()
                    .map(|hit| FindItem::Task {
                        task: hit.task,
                        score: Some(hit.score),
                    })
                    .collect(),
                cursor: cursor_text(next_cursor),
                semantic: None,
            },
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum ReadResponse {
    Find(Page<FindItem>),
    Get(RecordView),
    SessionHeads(Page<SessionHead>),
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum WriteResponse {
    Saved { id: RecordId, status: TaskStatus },
    Noted { id: RecordId },
}
