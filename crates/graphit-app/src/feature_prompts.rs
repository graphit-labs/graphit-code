//! The `live-search`, `dream` and `answer-refine` MCP prompts: the jobs Graphit's Live search,
//! Dream and Answer refinement give an agent CLI, offered to an agent already connected over MCP
//! so it does the job itself with Graphit's tools. Each prompt renders the same job template the CLI driver
//! uses (`templates/agent-instructions/features/`), with the MCP transport part.
use graphit_core::brand::Brand;
use graphit_runtime::{
    instructions::{InstructionValue, InstructionVariable},
    policy_instructions::{FeatureJob, FeatureTransport},
};
use rmcp::{
    ErrorData,
    model::{GetPromptRequestParams, GetPromptResult, Prompt, PromptArgument, PromptMessage, Role},
};

struct Spec {
    job: FeatureJob,
    description: &'static str,
    /// Name, description, required.
    arguments: &'static [(&'static str, &'static str, bool)],
}
const PROMPTS: [Spec; 3] = [
    Spec {
        job: FeatureJob::LiveSearch,
        description: "Live search: answer a question about one or more projects by combining code, docs, memories and tasks, citing each source.",
        arguments: &[
            ("question", "The question to answer.", false),
            (
                "projects",
                "Project ids to search, comma separated; omitted: every project graphit_projects lists.",
                false,
            ),
        ],
    },
    Spec {
        job: FeatureJob::Dream,
        description: "Dream: consolidate a project's memories (fold duplicates, delete redundant records) and apply it with graphit_dream_apply.",
        arguments: &[("project", "The project id.", true)],
    },
    Spec {
        job: FeatureJob::AnswerRefine,
        description: "Refine an Answer: correct, clarify or expand a saved Answer (or a passage of it), or answer a question about it, and save the change with graphit_answer_save.",
        arguments: &[
            ("answer", "The Answer id.", true),
            (
                "instruction",
                "What to change, or the question about it.",
                true,
            ),
            (
                "intent",
                "correct, clarify, expand or ask (default ask).",
                false,
            ),
            ("scope", "user (default) or project.", false),
            (
                "quote",
                "The selected passage, when the request concerns one.",
                false,
            ),
        ],
    },
];

/// The prompts, for `prompts/list`.
pub(crate) fn list() -> Vec<Prompt> {
    PROMPTS
        .iter()
        .map(|spec| {
            Prompt::new(
                spec.job.name(),
                Some(spec.description),
                Some(
                    spec.arguments
                        .iter()
                        .map(|(name, description, required)| {
                            PromptArgument::new(*name)
                                .with_description(*description)
                                .with_required(*required)
                        })
                        .collect(),
                ),
            )
        })
        .collect()
}

/// Render one prompt with its arguments, for `prompts/get`.
pub(crate) fn get(request: &GetPromptRequestParams) -> Result<GetPromptResult, ErrorData> {
    let spec = PROMPTS
        .iter()
        .find(|spec| spec.job.name() == request.name)
        .ok_or_else(|| ErrorData::invalid_params("unknown prompt", None))?;
    let argument = |name: &str| {
        request
            .arguments
            .as_ref()
            .and_then(|arguments| arguments.get(name))
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    for (name, _, required) in spec.arguments {
        if *required && argument(name).is_none() {
            return Err(ErrorData::invalid_params(
                format!("the `{name}` argument is required"),
                None,
            ));
        }
    }
    let list = |name: &str| -> Vec<&str> {
        argument(name)
            .map(|value| {
                value
                    .split(',')
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    };
    let projects = list("projects");
    let project = argument("project").unwrap_or_default();
    let question = argument("question").unwrap_or_default();
    let intent = match argument("intent").unwrap_or("ask") {
        intent @ ("correct" | "clarify" | "expand" | "ask") => intent,
        _ => {
            return Err(ErrorData::invalid_params(
                "`intent` is correct, clarify, expand or ask",
                None,
            ));
        }
    };
    let scope = match argument("scope").unwrap_or("user") {
        scope @ ("user" | "project") => scope,
        _ => {
            return Err(ErrorData::invalid_params(
                "`scope` is user or project",
                None,
            ));
        }
    };
    let text = crate::agent_service::feature_text(
        FeatureTransport::Mcp,
        spec.job,
        &[
            InstructionVariable {
                name: "sources",
                value: InstructionValue::TextList(&projects),
            },
            // A connected agent sees which search modes the tools accept.
            InstructionVariable {
                name: "semantic",
                value: InstructionValue::Bool(true),
            },
            InstructionVariable {
                name: "question",
                value: InstructionValue::Text(question),
            },
            InstructionVariable {
                name: "project_id",
                value: InstructionValue::Text(project),
            },
            InstructionVariable {
                name: "project_version",
                value: InstructionValue::Text("the selected version"),
            },
            InstructionVariable {
                name: "answer_id",
                value: InstructionValue::Text(argument("answer").unwrap_or_default()),
            },
            InstructionVariable {
                name: "answer_scope",
                value: InstructionValue::Text(scope),
            },
            InstructionVariable {
                name: "intent",
                value: InstructionValue::Text(intent),
            },
            InstructionVariable {
                name: "instruction",
                value: InstructionValue::Text(argument("instruction").unwrap_or_default()),
            },
            InstructionVariable {
                name: "quote",
                value: InstructionValue::Text(argument("quote").unwrap_or_default()),
            },
            InstructionVariable {
                name: "thread",
                value: InstructionValue::TextList(&[]),
            },
        ],
    )
    .map_err(|error| ErrorData::internal_error(error.to_string(), None))?;
    Ok(
        GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
            .with_description(spec.description),
    )
}

/// The server-instructions paragraph for clients that cannot run MCP prompts.
pub(crate) fn summary(brand: &Brand) -> String {
    let tool = |parts: &[&str]| brand.mcp_tool_name(parts).unwrap_or_default();
    format!(
        "\n\n## Feature prompts\n\nThis server offers the prompts `live-search`, `dream` and `answer-refine`: the jobs Graphit's Live search, Dream and Answer refinement give an agent, for you to do yourself. Clients without prompt support can follow them directly:\n- Live search: answer questions about one or more projects by combining `{ast}`, `{knowledge}`, `{memory}` and `{task}`; cite each source as a `graphit:` link (symbol, file, doc, memory, task or session).\n- Dream: list the project's memories with `{memory}`, then call `{dream}` once with the folds and deletions; Graphit validates every revision and applies the proposal.\n- Answer refinement: read the Answer with `{answer_get}`, check it against the code and docs, then save the corrected passage or document with `{answer_save}`.",
        ast = tool(&["ast", "search"]),
        knowledge = tool(&["knowledge", "search"]),
        memory = tool(&["memory", "search"]),
        task = tool(&["task", "find"]),
        dream = tool(&["dream", "apply"]),
        answer_get = tool(&["answer", "get"]),
        answer_save = tool(&["answer", "save"]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(name: &str, arguments: serde_json::Value) -> Result<GetPromptResult, ErrorData> {
        let mut request = GetPromptRequestParams::new(name);
        request.arguments = arguments.as_object().cloned();
        super::get(&request)
    }
    fn text(result: &GetPromptResult) -> String {
        serde_json::to_value(&result.messages[0].content).unwrap()["text"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    #[test]
    fn prompts_render_the_shared_job_text_with_the_mcp_part() {
        let names: Vec<_> = list().into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["live-search", "dream", "answer-refine"]);
        let live = text(
            &get(
                "live-search",
                serde_json::json!({"question": "Where are retries?"}),
            )
            .unwrap(),
        );
        assert!(live.contains("Cite every source"), "{live}");
        assert!(live.contains("graphit_projects"), "{live}");
        assert!(live.contains("Question: Where are retries?"), "{live}");
        let dream = text(&get("dream", serde_json::json!({"project": "P1"})).unwrap());
        assert!(
            dream.contains("graphit_dream_apply") && dream.contains("\"actions\""),
            "{dream}"
        );
        assert!(!dream.contains("{{"), "{dream}");
        let refine = text(
            &get(
                "answer-refine",
                serde_json::json!({"answer": "A1", "instruction": "Fix the port", "intent": "correct", "quote": "port 80"}),
            )
            .unwrap(),
        );
        assert!(
            refine.contains("graphit_answer_get")
                && refine.contains("id: \"A1\"")
                && refine.contains("Fix the port")
                && refine.contains("port 80")
                && refine.contains("replacement"),
            "{refine}"
        );
        assert!(get("answer-refine", serde_json::json!({"answer": "A1"})).is_err());
        assert!(
            get(
                "answer-refine",
                serde_json::json!({"answer": "A1", "instruction": "x", "intent": "edit"})
            )
            .is_err()
        );
        assert!(get("dream", serde_json::json!({})).is_err());
        assert!(get("nope", serde_json::json!({})).is_err());
    }

    #[test]
    fn the_cli_and_mcp_parts_share_one_job_text() {
        let variables = [
            InstructionVariable {
                name: "sources",
                value: InstructionValue::TextList(&[]),
            },
            InstructionVariable {
                name: "semantic",
                value: InstructionValue::Bool(true),
            },
        ];
        let cli = crate::agent_service::feature_text(
            FeatureTransport::Cli,
            FeatureJob::LiveSearch,
            &variables,
        )
        .unwrap();
        let mcp = text(&get("live-search", serde_json::json!({"question": "q"})).unwrap());
        let job = include_str!("../../../templates/agent-instructions/features/live-search.md");
        let first = job.lines().find(|line| !line.trim().is_empty()).unwrap();
        assert!(cli.contains(first) && mcp.contains(first), "{first}");
        assert!(
            cli.contains("Built-in file and shell tools are not available")
                && !mcp.contains("Built-in file and shell tools")
        );
        assert!(summary(&Brand::default()).contains("`live-search`"));
    }
}
