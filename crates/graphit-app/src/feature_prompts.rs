//! The `live-search`, `ask-docs` and `dream` MCP prompts: the jobs Graphit's Live search, Ask
//! and Dream give an agent CLI, offered to an agent already connected over MCP so it does the
//! job itself with Graphit's tools. Each prompt renders the same job template the CLI driver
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
        job: FeatureJob::AskDocs,
        description: "Ask the docs: answer a question from a project's Knowledge pages and cite them.",
        arguments: &[
            ("question", "The question to answer.", true),
            (
                "project",
                "The project id; omitted: the selected project.",
                false,
            ),
            (
                "slugs",
                "Answer from these pages only, comma separated.",
                false,
            ),
        ],
    },
    Spec {
        job: FeatureJob::Dream,
        description: "Dream: consolidate a project's memories (fold duplicates, delete redundant records) and apply it with graphit_dream_apply.",
        arguments: &[("project", "The project id.", true)],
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
    let slugs = list("slugs");
    let project = argument("project").unwrap_or_default();
    let question = argument("question").unwrap_or_default();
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
                name: "slugs",
                value: InstructionValue::TextList(&slugs),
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
        "\n\n## Feature prompts\n\nThis server offers the prompts `live-search`, `ask-docs` and `dream`: the jobs Graphit's Live search, Ask and Dream give an agent, for you to do yourself. Clients without prompt support can follow them directly:\n- Live search: answer questions about one or more projects by combining `{ast}`, `{knowledge}`, `{memory}` and `{task}`; cite each source as a `graphit:` link (symbol, file, doc, memory, task or session).\n- Ask the docs: find pages with `{search}`, read them with `{get}`, answer only from them and cite each as [[slug]].\n- Dream: list the project's memories with `{memory}`, then call `{dream}` once with the folds and deletions; Graphit validates every revision and applies the proposal.",
        ast = tool(&["ast", "search"]),
        knowledge = tool(&["knowledge", "search"]),
        memory = tool(&["memory", "search"]),
        task = tool(&["task", "find"]),
        search = tool(&["knowledge", "search"]),
        get = tool(&["knowledge", "get"]),
        dream = tool(&["dream", "apply"]),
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
        assert_eq!(names, ["live-search", "ask-docs", "dream"]);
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
        let ask = text(
            &get(
                "ask-docs",
                serde_json::json!({"question": "q", "project": "P1", "slugs": "a, b"}),
            )
            .unwrap(),
        );
        assert!(
            ask.contains("[[slug]]") && ask.contains("a, b") && ask.contains("P1"),
            "{ask}"
        );
        let dream = text(&get("dream", serde_json::json!({"project": "P1"})).unwrap());
        assert!(
            dream.contains("graphit_dream_apply") && dream.contains("\"actions\""),
            "{dream}"
        );
        assert!(!dream.contains("{{"), "{dream}");
        assert!(get("dream", serde_json::json!({})).is_err());
        assert!(get("nope", serde_json::json!({})).is_err());
    }

    #[test]
    fn the_cli_and_mcp_parts_share_one_job_text() {
        let cli =
            crate::agent_service::feature_text(FeatureTransport::Cli, FeatureJob::AskDocs, &[])
                .unwrap();
        let mcp = text(&get("ask-docs", serde_json::json!({"question": "q"})).unwrap());
        let job = include_str!("../../../templates/agent-instructions/features/ask-docs.md").trim();
        assert!(cli.contains(job) && mcp.contains(job));
        assert!(cli.contains("Do not request files or tools") && !mcp.contains("Do not request"));
        assert!(summary(&Brand::default()).contains("`ask-docs`"));
    }
}
