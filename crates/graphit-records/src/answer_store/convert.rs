//! Answer records over the Memory row layout: inputs, the Memory ⇄ Answer conversion and the
//! history and thread rebuilt from revisions.
use super::{
    model::{ANSWER_ATTRIBUTES, AnswerHead, AnswerQuote},
    types::*,
};
use crate::memory_store::{
    CreateMemory, Memory, MemoryHistory, MemoryMutation, RecordAnnotation, RecordExtension,
};
use crate::user_memory_store::UserMemoryHistory;

pub(super) fn head(memory: &Memory) -> Result<&AnswerHead, AnswerStoreError> {
    match &memory.extension {
        RecordExtension::Answer(head) => Ok(head),
        RecordExtension::None => Err(AnswerStoreError::Invalid("record without an Answer head")),
    }
}
pub(super) fn answer(memory: Memory, scope: AnswerScope) -> Result<Answer, AnswerStoreError> {
    let head = *match memory.extension {
        RecordExtension::Answer(head) => head,
        RecordExtension::None => {
            return Err(AnswerStoreError::Invalid("record without an Answer head"));
        }
    };
    Ok(Answer {
        id: memory.id,
        scope,
        revision: memory.revision,
        title: memory.title,
        question: head.question,
        document: memory.body,
        origin: head.origin,
        shared_from: head.shared_from,
        turn_count: head.turn_count,
        references: memory.references,
        reference_generation: memory.reference_generation,
        created_by: memory.created_by,
        updated_by: memory.updated_by,
        created_at: memory.created_at,
        updated_at: memory.updated_at,
    })
}

/// The title a question gets: its first non-blank line with collapsed whitespace, shortened
/// to [`MAX_TITLE_CHARS`] characters with an ellipsis.
pub fn title_from_question(question: &str) -> String {
    let line = question
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let collapsed = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= MAX_TITLE_CHARS {
        return collapsed;
    }
    let mut title: String = collapsed.chars().take(MAX_TITLE_CHARS - 1).collect();
    title.truncate(title.trim_end().len());
    title.push('…');
    title
}
pub(super) fn document(text: &str) -> Result<(), AnswerStoreError> {
    if text.trim().is_empty() {
        return Err(AnswerStoreError::Invalid("blank Answer document"));
    }
    if text.len() > MAX_DOCUMENT_BYTES {
        return Err(AnswerStoreError::Limit("Answer document bytes"));
    }
    Ok(())
}
/// The record a new Answer is stored as, and its head.
pub(super) fn create(input: NewAnswer) -> Result<(CreateMemory, AnswerHead), AnswerStoreError> {
    if input.question.trim().is_empty() {
        return Err(AnswerStoreError::Invalid("blank Answer question"));
    }
    if input.question.len() > MAX_QUESTION_BYTES {
        return Err(AnswerStoreError::Limit("Answer question bytes"));
    }
    document(&input.document)?;
    let title = match input.title {
        Some(title) => {
            let title = title.trim().to_owned();
            if title.is_empty() {
                return Err(AnswerStoreError::Invalid("blank Answer title"));
            }
            if title.chars().count() > MAX_TITLE_CHARS {
                return Err(AnswerStoreError::Limit("Answer title characters"));
            }
            title
        }
        None => title_from_question(&input.question),
    };
    Ok((
        CreateMemory {
            title,
            body: input.document,
            attributes: ANSWER_ATTRIBUTES,
            tags: Vec::new(),
            references: input.references,
        },
        AnswerHead {
            question: input.question,
            origin: input.origin,
            shared_from: None,
            turn_count: 0,
        },
    ))
}
/// Check that `quote` is exactly the passage at its byte offsets in `document`.
pub fn verify_quote(document: &str, quote: &AnswerQuote) -> Result<(), AnswerStoreError> {
    let range = usize::try_from(quote.start)
        .ok()
        .zip(usize::try_from(quote.end).ok())
        .filter(|(start, end)| start < end);
    match range.and_then(|(start, end)| document.get(start..end)) {
        Some(text) if text == quote.text => Ok(()),
        _ => Err(AnswerStoreError::QuoteMismatch),
    }
}
/// Replace the quoted passage of `document` with `text`.
pub fn splice(document: &str, quote: &AnswerQuote, text: &str) -> Result<String, AnswerStoreError> {
    verify_quote(document, quote)?;
    let (start, end) = (quote.start as usize, quote.end as usize);
    let mut next = String::with_capacity(document.len() - (end - start) + text.len());
    next.push_str(&document[..start]);
    next.push_str(text);
    next.push_str(&document[end..]);
    Ok(next)
}

/// One record's chain, independent of its scope's layout.
pub(super) struct Chain {
    pub created: Memory,
    pub creation_actor: String,
    pub events: Vec<Event>,
    pub deleted: bool,
}
pub(super) struct Event {
    pub actor: String,
    pub operation: MemoryMutation,
    pub after: Memory,
}
impl Chain {
    pub fn current(&self) -> &Memory {
        self.events.last().map_or(&self.created, |e| &e.after)
    }
    /// The reason recorded with the final tombstone, if the chain ends with one.
    pub fn deletion_reason(&self) -> Option<&str> {
        match self.events.last().map(|e| &e.operation) {
            Some(MemoryMutation::Delete(delete)) if self.deleted => Some(&delete.reason),
            _ => None,
        }
    }
    pub fn revisions(&self) -> Result<Vec<AnswerRevision>, AnswerStoreError> {
        let mut out = vec![AnswerRevision {
            revision: self.created.revision,
            by: self.creation_actor.clone(),
            at: self.created.created_at,
            change: AnswerChange::Created,
            title: self.created.title.clone(),
            document: self.created.body.clone(),
        }];
        for event in &self.events {
            let change = match &event.operation {
                MemoryMutation::Update(update) => match &update.change.annotation {
                    Some(RecordAnnotation::AnswerTurn(turn)) => {
                        AnswerChange::Turn { turn: turn.clone() }
                    }
                    Some(RecordAnnotation::AnswerShare(share)) => AnswerChange::Share {
                        share: share.clone(),
                    },
                    None => AnswerChange::Updated,
                },
                MemoryMutation::Delete(delete) => AnswerChange::Deleted {
                    reason: delete.reason.clone(),
                },
                _ => return Err(AnswerStoreError::Invalid("Memory-only Answer mutation")),
            };
            out.push(AnswerRevision {
                revision: event.after.revision,
                by: event.actor.clone(),
                at: event.after.updated_at,
                change,
                title: event.after.title.clone(),
                document: event.after.body.clone(),
            });
        }
        Ok(out)
    }
    pub fn thread(&self) -> Result<Vec<AnswerThreadEntry>, AnswerStoreError> {
        let created = head(&self.created)?;
        let mut out = vec![AnswerThreadEntry::Question {
            revision: self.created.revision,
            by: self.creation_actor.clone(),
            at: self.created.created_at,
            question: created.question.clone(),
            origin: created.origin.clone(),
        }];
        for event in &self.events {
            let MemoryMutation::Update(update) = &event.operation else {
                continue;
            };
            let (revision, by, at) = (
                event.after.revision,
                event.actor.clone(),
                event.after.updated_at,
            );
            match &update.change.annotation {
                Some(RecordAnnotation::AnswerTurn(turn)) => out.push(AnswerThreadEntry::Turn {
                    revision,
                    by,
                    at,
                    turn: turn.clone(),
                }),
                Some(RecordAnnotation::AnswerShare(share)) => out.push(AnswerThreadEntry::Share {
                    revision,
                    by,
                    at,
                    share: share.clone(),
                }),
                None => {}
            }
        }
        Ok(out)
    }
}
impl From<MemoryHistory> for Chain {
    fn from(h: MemoryHistory) -> Self {
        Self {
            created: h.creation.memory,
            creation_actor: h.creation.actor,
            events: h
                .revisions
                .into_iter()
                .map(|r| Event {
                    actor: r.actor,
                    operation: r.operation,
                    after: r.after,
                })
                .collect(),
            deleted: h.deleted,
        }
    }
}
impl From<UserMemoryHistory> for Chain {
    fn from(h: UserMemoryHistory) -> Self {
        user_chain(h.creation, h.revisions, h.deleted)
    }
}
impl From<crate::user_memory_store::store::Chain> for Chain {
    fn from(c: crate::user_memory_store::store::Chain) -> Self {
        user_chain(c.creation, c.revisions, c.deleted)
    }
}
fn user_chain(
    creation: crate::user_memory_store::UserCreationMemory,
    revisions: Vec<crate::user_memory_store::UserMemoryRevision>,
    deleted: bool,
) -> Chain {
    Chain {
        created: creation.memory,
        creation_actor: creation.actor,
        events: revisions
            .into_iter()
            .map(|r| Event {
                actor: r.actor,
                operation: r.operation,
                after: r.after,
            })
            .collect(),
        deleted,
    }
}
/// Whether a destination chain ending in a tombstone is a prefix of the chain about to replace
/// it: same creation and the same states up to the revision before its tombstone.
pub(super) fn replaceable(
    created: &Memory,
    afters: &[&Memory],
    deleted: bool,
    source_created: &Memory,
    source_afters: &[&Memory],
) -> bool {
    let Some((_, kept)) = afters.split_last() else {
        return false;
    };
    deleted
        && created == source_created
        && kept.len() < source_afters.len()
        && kept.iter().zip(source_afters).all(|(a, b)| a == b)
}
