use super::*;
use crate::{
    answer_store::model::{
        AnswerHead, AnswerIntent, AnswerOrigin, AnswerShare, AnswerShareAction, AnswerTurn,
    },
    memory_attributes::{MemoryAttributes, MemoryClass},
    memory_store::{
        MemoryEmbeddingIdentity, RecordAnnotation, lexical_search,
        prepare_memory_embedding_document, rows,
    },
    user_memory_store::rows::user_schema,
};
use graphit_auth::Permission;

fn memory() -> Memory {
    Memory {
        id: "01KSH1CRFFG8Z74B5ZS78WW809".parse().unwrap(),
        revision: 1,
        title: "How are records versioned?".into(),
        body: "Each project version is a Lance branch.".into(),
        attributes: MemoryAttributes {
            classification: MemoryClass::Fact,
            mandatory: false,
            important: false,
        },
        tags: vec![],
        references: vec![],
        reference_generation: 1,
        created_by: ulid::Ulid::from(10u128).to_string(),
        updated_by: ulid::Ulid::from(10u128).to_string(),
        created_at: 1,
        updated_at: 1,
        extension: RecordExtension::None,
    }
}
fn head() -> AnswerHead {
    AnswerHead {
        question: "How are records versioned per branch?".into(),
        origin: AnswerOrigin::Live {
            live_session_id: "live-1".into(),
            turn_id: "turn-1".into(),
            project_id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".parse().unwrap(),
            project_version: "main".into(),
            binding: "opencode".into(),
            model: None,
            contexts: vec![],
        },
        shared_from: None,
        turn_count: 0,
    }
}
fn answer() -> Memory {
    Memory {
        extension: RecordExtension::Answer(Box::new(head())),
        ..memory()
    }
}

#[test]
fn corpus_names_module_folder_and_permissions() {
    assert_eq!(Corpus::Memory.dir(), "memory");
    assert_eq!(Corpus::Answer.dir(), "answer");
    assert_eq!(Corpus::Memory.module(), Module::Memory);
    assert_eq!(Corpus::Answer.module(), Module::Answer);
    assert_eq!(Corpus::Answer.module().name(), Corpus::Answer.dir());
    assert_eq!(Corpus::Memory.read(), Permission::Read(Module::Memory));
    assert_eq!(Corpus::Answer.read(), Permission::Read(Module::Answer));
    assert_eq!(
        Corpus::Memory.write(WritePolicy::Ordinary).unwrap(),
        Permission::WriteMemory
    );
    assert_eq!(
        Corpus::Memory.write(WritePolicy::Fenced).unwrap(),
        Permission::WriteFencedMemory
    );
    assert_eq!(
        Corpus::Answer.write(WritePolicy::Ordinary).unwrap(),
        Permission::MutateModule(Module::Answer)
    );
    assert!(Corpus::Answer.write(WritePolicy::Fenced).is_err());
    assert_eq!(Corpus::Memory.self_kind(), "memory");
    assert_eq!(Corpus::Answer.self_kind(), "answer");
    assert_eq!(Corpus::Memory.git_module(), GitRecordModule::Memory);
    assert_eq!(Corpus::Answer.git_module(), GitRecordModule::Answer);
    assert_ne!(Corpus::Memory.fts_index(), Corpus::Answer.fts_index());
    for corpus in Corpus::ALL {
        assert_eq!(Corpus::from_recipe(corpus.recipe()), Some(corpus));
    }
    assert_eq!(Corpus::from_recipe("other-recipe"), None);
}

#[test]
fn every_corpus_layout_has_its_own_schema_label() {
    let label = |schema: &arrow_schema::Schema| schema.metadata()["graphit.memory.layout"].clone();
    let mut labels = std::collections::HashSet::new();
    for corpus in Corpus::ALL {
        for layout in [MemoryLayout::Project, MemoryLayout::User] {
            let schema = rows::schema_for(corpus, layout);
            assert_eq!(label(&schema), corpus.layout_label(layout));
            assert!(labels.insert(label(&schema)));
        }
        assert_eq!(
            rows::schema(corpus),
            rows::schema_for(corpus, MemoryLayout::Project)
        );
        assert_eq!(
            user_schema(corpus),
            rows::schema_for(corpus, MemoryLayout::User)
        );
    }
    // Memory keeps its existing labels; the corpora differ only in metadata.
    assert_eq!(
        label(&rows::schema(Corpus::Memory)),
        "project-v2-embedding-list"
    );
    assert_eq!(
        label(&user_schema(Corpus::Memory)),
        "user-v1-embedding-list"
    );
    assert_ne!(rows::schema(Corpus::Memory), rows::schema(Corpus::Answer));
    assert_eq!(
        rows::schema(Corpus::Memory).fields(),
        rows::schema(Corpus::Answer).fields()
    );
}

#[test]
fn lexical_paths_cover_head_creation_and_revision_payloads() {
    let memory = Corpus::Memory.lexical_paths();
    assert_eq!(memory.len(), 12);
    assert!(memory.contains(&"memory.tags"));
    let paths = Corpus::Answer.lexical_paths();
    for prefix in ["", "memory.", "after."] {
        for field in ["title", "body", "extension.answer.question"] {
            assert!(paths.contains(&format!("{prefix}{field}").as_str()));
        }
    }
    assert!(!paths.iter().any(|path| path.ends_with("tags")));
    let expanded = lexical_search::expand(Corpus::Answer, "branch", 4096).unwrap();
    assert!(expanded.contains("after.extension.answer.question,str,branch"));
    assert_eq!(expanded.split(';').count(), paths.len());
    // The question really is at that path in a head payload.
    let payload = serde_json::to_value(answer()).unwrap();
    assert_eq!(
        payload["extension"]["answer"]["question"],
        head().question.as_str()
    );
}

#[test]
fn memory_records_reject_any_extension_or_annotation() {
    Corpus::Memory.validate(&memory()).unwrap();
    assert!(Corpus::Memory.validate(&answer()).is_err());
    Corpus::Memory
        .validate_update(&UpdateMemory::default())
        .unwrap();
    let extension = UpdateMemory {
        extension: Some(RecordExtension::Answer(Box::new(head()))),
        ..UpdateMemory::default()
    };
    assert!(Corpus::Memory.validate_update(&extension).is_err());
    let annotation = UpdateMemory {
        annotation: Some(RecordAnnotation::AnswerShare(Box::new(AnswerShare {
            action: AnswerShareAction::Shared,
            by: "user".into(),
            at: 2,
            project_id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".parse().unwrap(),
            project_version: "main".into(),
            source_revision: 1,
        }))),
        ..UpdateMemory::default()
    };
    assert!(Corpus::Memory.validate_update(&annotation).is_err());
    // A Memory without an extension serializes exactly as before.
    assert!(
        serde_json::to_value(memory())
            .unwrap()
            .get("extension")
            .is_none()
    );
}

#[test]
fn answers_need_their_head_no_tags_and_constant_attributes() {
    Corpus::Answer.validate(&answer()).unwrap();
    assert!(Corpus::Answer.validate(&memory()).is_err());
    let tagged = Memory {
        tags: vec!["tag".into()],
        ..answer()
    };
    assert!(Corpus::Answer.validate(&tagged).is_err());
    let important = Memory {
        attributes: MemoryAttributes {
            important: true,
            ..crate::answer_store::model::ANSWER_ATTRIBUTES
        },
        ..answer()
    };
    assert!(Corpus::Answer.validate(&important).is_err());
    let mut blank = head();
    blank.question = " ".into();
    let blank = Memory {
        extension: RecordExtension::Answer(Box::new(blank)),
        ..answer()
    };
    assert!(Corpus::Answer.validate(&blank).is_err());

    let turn = UpdateMemory {
        body: Some("Each version is a branch; USER answers are not versioned.".into()),
        annotation: Some(RecordAnnotation::AnswerTurn(Box::new(AnswerTurn {
            turn_id: "refine-1".into(),
            intent: AnswerIntent::Expand,
            instruction: "Mention USER answers".into(),
            quote: None,
            reply: "Expanded.".into(),
            binding: Some("opencode".into()),
            model: None,
            from_revision: 1,
            to_revision: 2,
        }))),
        ..UpdateMemory::default()
    };
    Corpus::Answer.validate_update(&turn).unwrap();
    for invalid in [
        UpdateMemory {
            tags: Some(vec!["tag".into()]),
            ..UpdateMemory::default()
        },
        UpdateMemory {
            important: Some(true),
            ..UpdateMemory::default()
        },
        UpdateMemory {
            classification: Some(MemoryClass::Decision),
            ..UpdateMemory::default()
        },
        UpdateMemory {
            extension: Some(RecordExtension::None),
            ..UpdateMemory::default()
        },
    ] {
        assert!(Corpus::Answer.validate_update(&invalid).is_err());
    }
}

#[test]
fn embedding_text_and_recipe_follow_the_corpus() {
    assert_eq!(
        Corpus::Memory.embedding_text(&memory()).unwrap(),
        serde_json::to_string(&(&memory().title, &memory().body, &memory().tags)).unwrap()
    );
    assert_eq!(
        Corpus::Answer.embedding_text(&answer()).unwrap(),
        serde_json::to_string(&(&answer().title, &head().question, &answer().body)).unwrap()
    );
    assert!(Corpus::Answer.embedding_text(&memory()).is_err());
    assert!(Corpus::Memory.embedding_text(&answer()).is_err());
    let identity = MemoryEmbeddingIdentity::new(
        [1; 32],
        std::num::NonZeroU32::new(2).unwrap(),
        ANSWER_DOCUMENT_RECIPE.into(),
    )
    .unwrap();
    assert_eq!(identity.corpus(), Corpus::Answer);
    let document = prepare_memory_embedding_document(&answer(), &identity).unwrap();
    assert_eq!(
        document.text(),
        Corpus::Answer.embedding_text(&answer()).unwrap()
    );
    assert!(prepare_memory_embedding_document(&memory(), &identity).is_err());
    assert!(
        MemoryEmbeddingIdentity::new(
            [1; 32],
            std::num::NonZeroU32::new(2).unwrap(),
            "unknown".into()
        )
        .is_err()
    );
}

#[test]
fn update_annotations_persist_with_the_revision_operation() {
    use crate::memory_store::{MemoryUpdate, model::StoredUpdate};
    let update = MemoryUpdate {
        expected_revision: 1,
        idempotency_key: "refine-1".into(),
        reason: String::new(),
        change: UpdateMemory {
            body: Some("new".into()),
            extension: Some(RecordExtension::Answer(Box::new(head()))),
            annotation: Some(RecordAnnotation::AnswerTurn(Box::new(AnswerTurn {
                turn_id: "refine-1".into(),
                intent: AnswerIntent::Edit,
                instruction: "note".into(),
                quote: Some(crate::answer_store::model::AnswerQuote {
                    text: "Each".into(),
                    start: 0,
                    end: 4,
                }),
                reply: String::new(),
                binding: None,
                model: None,
                from_revision: 1,
                to_revision: 2,
            }))),
            ..UpdateMemory::default()
        },
    };
    let stored = serde_json::to_string(&StoredUpdate::from(update.clone())).unwrap();
    let back: MemoryUpdate = serde_json::from_str::<StoredUpdate>(&stored)
        .unwrap()
        .into();
    assert_eq!(back, update);
    // A plain Memory update stores no new fields.
    let plain = MemoryUpdate {
        change: UpdateMemory {
            body: Some("new".into()),
            ..UpdateMemory::default()
        },
        ..update
    };
    let stored = serde_json::to_value(StoredUpdate::from(plain)).unwrap();
    assert!(stored.get("extension").is_none() && stored.get("annotation").is_none());
}
