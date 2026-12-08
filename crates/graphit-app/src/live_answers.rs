//! Every completed Live search turn is kept as the asker's USER Answer, once per
//! `live:{session}:{turn}`. Saving never fails the turn: a failure is reported as
//! `saved: false`.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]

use crate::knowledge_live::{AnswerLink, ArtifactSelection};
use graphit_auth::Principal;
use graphit_core::file_io::SnapshotContext;
use graphit_records::{
    answer_store::{NativeUserAnswerStore, NewAnswer, model::AnswerOrigin},
    memory_store::MemoryStoreWriteLimits,
};
use std::sync::Arc;

/// One completed turn.
pub(crate) struct LiveTurn<'a> {
    pub session_id: &'a str,
    pub turn_id: &'a str,
    pub question: &'a str,
    pub answer: &'a str,
    pub project_id: &'a str,
    pub project_version: &'a str,
    pub binding: &'a str,
    pub model: &'a str,
    pub artifacts: &'a [ArtifactSelection],
}

/// Saves completed turns with the write limits of the record service.
#[derive(Clone)]
pub(crate) struct LiveAnswers {
    pub limits: MemoryStoreWriteLimits,
    /// Wakes the background embedding of the asker's USER Answers after a save.
    pub embeddings: Option<crate::task_server::TaskServer>,
}
impl LiveAnswers {
    /// The idempotency key of one turn's Answer.
    pub(crate) fn key(session_id: &str, turn_id: &str) -> String {
        format!("live:{session_id}:{turn_id}")
    }

    /// Save `turn` as `principal`'s USER Answer; a retried turn returns the Answer it made.
    pub(crate) async fn capture(
        &self,
        original: &Arc<SnapshotContext>,
        principal: &Principal,
        turn: LiveTurn<'_>,
    ) -> AnswerLink {
        let failed = AnswerLink {
            answer_id: None,
            revision: None,
            saved: false,
        };
        if turn.answer.trim().is_empty() {
            return failed;
        }
        let Ok(project_id) = turn.project_id.parse() else {
            return failed;
        };
        let input = NewAnswer {
            question: turn.question.to_owned(),
            document: turn.answer.to_owned(),
            title: None,
            origin: AnswerOrigin::Live {
                live_session_id: turn.session_id.to_owned(),
                turn_id: turn.turn_id.to_owned(),
                project_id,
                project_version: turn.project_version.to_owned(),
                binding: turn.binding.to_owned(),
                model: (!turn.model.is_empty()).then(|| turn.model.to_owned()),
                contexts: turn
                    .artifacts
                    .iter()
                    .map(|artifact| {
                        format!(
                            "{}:{}@{}",
                            artifact.artifact_type, artifact.id, artifact.version
                        )
                    })
                    .collect(),
            },
            references: None,
        };
        match NativeUserAnswerStore::capture(
            original,
            principal,
            Self::key(turn.session_id, turn.turn_id),
            input,
            self.limits,
        )
        .await
        {
            Ok(answer) => {
                if let Some(tasks) = &self.embeddings {
                    tasks.wake_user_answer_embeddings(principal.clone()).await;
                }
                AnswerLink {
                    answer_id: Some(answer.id.to_string()),
                    revision: Some(answer.revision),
                    saved: true,
                }
            }
            Err(error) => {
                tracing::warn!(%error, "Live turn not saved as an Answer");
                failed
            }
        }
    }
}
