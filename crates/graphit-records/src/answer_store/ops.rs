//! Answer operations shared by the PROJECT and USER facades; `Side` selects the store.
use super::{
    convert::{self, Chain},
    model::{AnswerHead, AnswerIntent, AnswerTurn},
    types::*,
};
use crate::{
    corpus::Corpus,
    memory_store::{
        Memory, MemoryId, MemoryListFilter, MemoryListRead, MemoryStoreReadLimits,
        MemoryStoreWriteLimits, NativeMemoryStore, RecordAnnotation, RecordExtension, UpdateMemory,
        WritePolicy,
    },
    user_memory_store::{NativeUserMemoryStore, UserMemoryListRead},
};
use graphit_auth::Principal;
use graphit_core::file_io::SnapshotContext;
use std::{num::NonZeroU64, sync::Arc};

const CORPUS: Corpus = Corpus::Answer;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Side {
    Project,
    User,
}
impl Side {
    pub fn scope(self, admission: &Principal) -> Result<AnswerScope, AnswerStoreError> {
        Ok(match self {
            Self::User => AnswerScope::User,
            Self::Project => {
                let project = admission.project()?;
                AnswerScope::Project {
                    project_id: crate::storage::project_id::<crate::memory_store::MemoryStoreError>(
                        project.scope,
                    )?,
                    version: project.version.version().to_owned(),
                }
            }
        })
    }
    pub fn answer(self, admission: &Principal, memory: Memory) -> Result<Answer, AnswerStoreError> {
        convert::answer(memory, self.scope(admission)?)
    }
    pub async fn chain(
        self,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        limits: MemoryStoreReadLimits,
    ) -> Result<Option<Chain>, AnswerStoreError> {
        Ok(match self {
            Self::Project => NativeMemoryStore::history_in(CORPUS, original, admission, id, limits)
                .await?
                .map(Chain::from),
            Self::User => {
                NativeUserMemoryStore::history_in(CORPUS, original, admission, id, limits)
                    .await?
                    .map(Chain::from)
            }
        })
    }
    pub async fn current(
        self,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        limits: MemoryStoreReadLimits,
    ) -> Result<Option<Memory>, AnswerStoreError> {
        Ok(match self {
            Self::Project => NativeMemoryStore::get_in(CORPUS, original, admission, id, limits)
                .await?
                .map(|d| d.memory),
            Self::User => NativeUserMemoryStore::get_in(CORPUS, original, admission, id, limits)
                .await?
                .map(|d| d.memory),
        })
    }
    pub async fn mutate(
        self,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        expected: NonZeroU64,
        change: Option<UpdateMemory>,
        reason: String,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Memory, AnswerStoreError> {
        Ok(match self {
            Self::Project => {
                NativeMemoryStore::mutate_expected_in(
                    CORPUS, original, admission, id, expected, change, reason, limits,
                )
                .await?
            }
            Self::User => {
                NativeUserMemoryStore::mutate_expected_in(
                    CORPUS, original, admission, id, expected, change, reason, limits,
                )
                .await?
            }
        })
    }

    pub async fn create(
        self,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        key: Option<String>,
        input: NewAnswer,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Answer, AnswerStoreError> {
        let (input, head) = convert::create(input)?;
        let extension = RecordExtension::Answer(Box::new(head));
        let memory = match self {
            Self::Project => {
                NativeMemoryStore::create_with_policy(
                    CORPUS,
                    original,
                    admission,
                    key,
                    input,
                    extension,
                    limits,
                    WritePolicy::Ordinary,
                )
                .await?
            }
            Self::User => {
                crate::user_memory_store::store::create_with_policy(
                    CORPUS,
                    original,
                    admission,
                    key,
                    input,
                    extension,
                    limits,
                    WritePolicy::Ordinary,
                )
                .await?
            }
        };
        self.answer(admission, memory)
    }

    /// Record one turn (a refinement or a direct edit) as the next revision of `id`.
    /// Retrying a turn that already produced that revision returns it.
    pub async fn turn(
        self,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        expected: NonZeroU64,
        turn: AnswerTurn,
        document: Option<String>,
        references: Option<Vec<crate::memory_store::MemoryReference>>,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Answer, AnswerStoreError> {
        if turn.turn_id.trim().is_empty() {
            return Err(AnswerStoreError::Invalid("blank Answer turn id"));
        }
        if turn.from_revision != expected.get()
            || Some(turn.to_revision) != expected.get().checked_add(1)
        {
            return Err(AnswerStoreError::Invalid("Answer turn revisions"));
        }
        if let Some(document) = &document {
            convert::document(document)?;
        }
        let current = self
            .current(original, admission, id, limits.read)
            .await?
            .ok_or(AnswerStoreError::NotFound)?;
        if current.revision != expected.get() {
            return self
                .retried(original, admission, id, &turn, current, expected, limits)
                .await;
        }
        if let Some(quote) = &turn.quote {
            convert::verify_quote(&current.body, quote)?;
        }
        let mut head: AnswerHead = convert::head(&current)?.clone();
        head.turn_count = head
            .turn_count
            .checked_add(1)
            .ok_or(AnswerStoreError::Invalid("Answer turn count"))?;
        let change = UpdateMemory {
            body: document.filter(|d| *d != current.body),
            references,
            extension: Some(RecordExtension::Answer(Box::new(head))),
            annotation: Some(RecordAnnotation::AnswerTurn(Box::new(turn.clone()))),
            ..UpdateMemory::default()
        };
        match self
            .mutate(
                original,
                admission,
                id,
                expected,
                Some(change),
                String::new(),
                limits,
            )
            .await
        {
            Err(AnswerStoreError::RevisionConflict { .. }) => {
                let current = self
                    .current(original, admission, id, limits.read)
                    .await?
                    .ok_or(AnswerStoreError::NotFound)?;
                self.retried(original, admission, id, &turn, current, expected, limits)
                    .await
            }
            result => self.answer(admission, result?),
        }
    }
    /// The revision `turn` already produced, or the revision conflict.
    async fn retried(
        self,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        turn: &AnswerTurn,
        current: Memory,
        expected: NonZeroU64,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Answer, AnswerStoreError> {
        let conflict = AnswerStoreError::RevisionConflict {
            expected: expected.get(),
            actual: current.revision,
        };
        let Some(chain) = self.chain(original, admission, id, limits.read).await? else {
            return Err(conflict);
        };
        let done = chain.events.iter().any(|event| {
            event.after.revision == turn.to_revision
                && matches!(
                    &event.operation,
                    crate::memory_store::MemoryMutation::Update(update)
                        if matches!(&update.change.annotation,
                            Some(RecordAnnotation::AnswerTurn(stored)) if stored.turn_id == turn.turn_id)
                )
        });
        if done && !chain.deleted {
            return self.answer(admission, chain.current().clone());
        }
        Err(conflict)
    }

    pub async fn edit(
        self,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        input: EditAnswer,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Answer, AnswerStoreError> {
        if input.edit.is_none() && input.references.is_none() {
            return Err(AnswerStoreError::Invalid("empty Answer edit"));
        }
        let expected = input.expected_revision;
        let next = expected
            .get()
            .checked_add(1)
            .ok_or(AnswerStoreError::Invalid("Answer revision overflow"))?;
        let turn_id = input
            .turn_id
            .unwrap_or_else(|| ulid::Ulid::generate().to_string());
        let (document, quote) = match input.edit {
            None => (None, None),
            Some(AnswerEdit::Document(document)) => (Some(document), None),
            Some(AnswerEdit::Replacement { quote, text }) => {
                let current = self
                    .current(original, admission, id, limits.read)
                    .await?
                    .ok_or(AnswerStoreError::NotFound)?;
                if current.revision != expected.get() {
                    // A retried edit already applied, or a real conflict.
                    let turn = edit_turn(
                        turn_id,
                        input.note,
                        Some(quote),
                        input.binding,
                        input.model,
                        expected,
                        next,
                    );
                    return self
                        .retried(original, admission, id, &turn, current, expected, limits)
                        .await;
                }
                (
                    Some(convert::splice(&current.body, &quote, &text)?),
                    Some(quote),
                )
            }
        };
        let turn = edit_turn(
            turn_id,
            input.note,
            quote,
            input.binding,
            input.model,
            expected,
            next,
        );
        self.turn(
            original,
            admission,
            id,
            expected,
            turn,
            document,
            input.references,
            limits,
        )
        .await
    }

    pub async fn list(
        self,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        page: AnswerPage,
        limits: MemoryStoreReadLimits,
    ) -> Result<AnswerList, AnswerStoreError> {
        let memories = self.heads(original, admission, limits).await?;
        let total = memories.len();
        let answers = memories
            .into_iter()
            .skip(page.offset)
            .take(page.limit.get())
            .map(|m| self.answer(admission, m).map(|a| AnswerSummary::from(&a)))
            .collect::<Result<Vec<_>, _>>()?;
        let end = page.offset.saturating_add(answers.len());
        Ok(AnswerList {
            answers,
            total,
            next_offset: (end < total).then_some(end),
        })
    }
    /// Live Answers, newest first.
    pub async fn heads(
        self,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        limits: MemoryStoreReadLimits,
    ) -> Result<Vec<Memory>, AnswerStoreError> {
        let filter = MemoryListFilter::default();
        Ok(match self {
            Self::Project => {
                match NativeMemoryStore::list_in(CORPUS, original, admission, filter, limits)
                    .await?
                {
                    MemoryListRead::NoCorpus => Vec::new(),
                    MemoryListRead::Published { memories, .. } => memories,
                }
            }
            Self::User => {
                match NativeUserMemoryStore::list_in(CORPUS, original, admission, filter, limits)
                    .await?
                {
                    UserMemoryListRead::NoCorpus => Vec::new(),
                    UserMemoryListRead::Published { memories, .. } => memories,
                }
            }
        })
    }

    pub async fn get(
        self,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        options: AnswerGetOptions,
        limits: MemoryStoreReadLimits,
    ) -> Result<Option<AnswerDetail>, AnswerStoreError> {
        if !options.history && !options.thread {
            return match self.current(original, admission, id, limits).await? {
                Some(memory) => Ok(Some(AnswerDetail {
                    answer: self.answer(admission, memory)?,
                    revisions: None,
                    thread: None,
                })),
                None => Ok(None),
            };
        }
        let Some(chain) = self
            .chain(original, admission, id, limits)
            .await?
            .filter(|c| !c.deleted)
        else {
            return Ok(None);
        };
        Ok(Some(AnswerDetail {
            revisions: options.history.then(|| chain.revisions()).transpose()?,
            thread: options.thread.then(|| chain.thread()).transpose()?,
            answer: self.answer(admission, chain.current().clone())?,
        }))
    }
    pub async fn history(
        self,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        limits: MemoryStoreReadLimits,
    ) -> Result<Option<AnswerHistory>, AnswerStoreError> {
        let Some(chain) = self.chain(original, admission, id, limits).await? else {
            return Ok(None);
        };
        Ok(Some(AnswerHistory {
            revisions: chain.revisions()?,
            deleted: chain.deleted,
            answer: self.answer(admission, chain.current().clone())?,
        }))
    }
    pub async fn delete(
        self,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        expected: NonZeroU64,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Answer, AnswerStoreError> {
        let memory = self
            .mutate(
                original,
                admission,
                id,
                expected,
                None,
                String::new(),
                limits,
            )
            .await?;
        self.answer(admission, memory)
    }
}

fn edit_turn(
    turn_id: String,
    note: Option<String>,
    quote: Option<super::model::AnswerQuote>,
    binding: Option<String>,
    model: Option<String>,
    expected: NonZeroU64,
    next: u64,
) -> AnswerTurn {
    AnswerTurn {
        turn_id,
        intent: AnswerIntent::Edit,
        instruction: note.unwrap_or_default(),
        quote,
        reply: String::new(),
        binding,
        model,
        from_revision: expected.get(),
        to_revision: next,
    }
}
