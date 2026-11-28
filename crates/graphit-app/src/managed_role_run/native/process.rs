//! Existing CLI adapters for a single authorized Role child.
use crate::cli_launch_policy::CliLaunchPolicy;
use graphit_ai::{
    cli_antigravity, cli_claude,
    cli_codex::{self, CodexSink, CodexStreamLimits},
    cli_cursor,
    cli_kimi_print::{self, KimiPrintEvent, KimiPrintEventData, KimiPrintSink},
    cli_qwen,
    cli_stream::{StreamLimits, StreamProtocol, StreamSink},
    cli_stream_wire::StreamEvent,
    codex_completion::{AttemptPurpose, CodexCompletionRun, CompletionOutcome},
};
use graphit_core::file_io::SnapshotContext;
use graphit_hub::NativeBinding;
use graphit_process::{Request, SinkFailure};
use std::{
    error::Error,
    ffi::{OsStr, OsString},
    io,
    path::Path,
    sync::Arc,
};

pub(super) type NativeFailure = Box<dyn Error + Send + Sync>;
pub(super) struct ProcessResult {
    pub answer: Option<String>,
    pub failure: Option<NativeFailure>,
}
struct Sink<'a>(&'a (dyn Fn() -> io::Result<()> + Sync));
impl CodexSink for Sink<'_> {
    async fn push<'a>(
        &'a mut self,
        _: graphit_ai::cli_codex_wire::CodexEventView<'a>,
        original: &'a SnapshotContext,
    ) -> Result<(), SinkFailure> {
        original
            .check()
            .and_then(|()| (self.0)())
            .map_err(|_| SinkFailure::ConsumerFailed)
    }
}
impl<P: StreamProtocol + 'static> StreamSink<P> for Sink<'_> {
    async fn push<'a, 'e>(
        &'a mut self,
        _: &'a StreamEvent<'e, P::Data<'e>>,
        original: &'a SnapshotContext,
    ) -> Result<(), SinkFailure> {
        original
            .check()
            .and_then(|()| (self.0)())
            .map_err(|_| SinkFailure::ConsumerFailed)
    }
}

struct KimiSink {
    answer: String,
    response_bytes: usize,
}
impl KimiPrintSink for KimiSink {
    async fn push<'a>(
        &'a mut self,
        event: KimiPrintEvent<'a>,
        original: &'a SnapshotContext,
    ) -> Result<(), SinkFailure> {
        original.check().map_err(|_| SinkFailure::ConsumerFailed)?;
        if let KimiPrintEventData::Assistant {
            content: Some(content),
            ..
        } = event.data
        {
            self.answer
                .len()
                .checked_add(content.len())
                .filter(|&size| size <= self.response_bytes)
                .ok_or(SinkFailure::ConsumerFailed)?;
            self.answer
                .try_reserve(content.len())
                .map_err(|_| SinkFailure::ConsumerFailed)?;
            self.answer.push_str(&content);
        }
        Ok(())
    }
}

pub(in crate::managed_role_run) struct Input<'a> {
    pub binding: NativeBinding,
    pub program: &'a Path,
    pub cwd: &'a Path,
    pub profile: &'a Path,
    pub environment: Vec<(OsString, OsString)>,
    pub name: &'a str,
    pub instructions: &'a str,
    pub allows_shell: bool,
    pub model: Option<&'a str>,
    pub prompt: String,
}
/// Native profile selection uses only documented host fields and the captured Role body.
pub(super) async fn run(
    original: &Arc<SnapshotContext>,
    input: Input<'_>,
    recheck: &(dyn Fn() -> io::Result<()> + Sync),
) -> io::Result<ProcessResult> {
    recheck()?;
    original.check()?;
    let policy = CliLaunchPolicy::capture();
    let mut args: Vec<OsString> = Vec::new();
    let mut prompt = input.prompt;
    match input.binding {
        NativeBinding::Codex => {
            args.extend(["exec", "--json", "--skip-git-repo-check", "-c"].map(OsString::from));
            args.push(
                format!(
                    "developer_instructions={}",
                    serde_json::to_string(input.instructions)?
                )
                .into(),
            );
            args.push("-c".into());
            args.push(format!("features.shell_tool={}", input.allows_shell).into());
        }
        NativeBinding::Claude => {
            args.extend(
                [
                    "--print",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--include-partial-messages",
                    "--agent",
                    input.name,
                ]
                .map(OsString::from),
            );
        }
        NativeBinding::Cursor => {
            args.extend(["--print", "--output-format", "stream-json"].map(OsString::from));
            prompt = format!("{}\n\n{prompt}", input.instructions);
        }
        NativeBinding::Qwen => {
            args.extend(
                [
                    "--input-format",
                    "text",
                    "--output-format",
                    "stream-json",
                    "--include-partial-messages",
                    "--system-prompt",
                    input.instructions,
                ]
                .map(OsString::from),
            );
        }
        NativeBinding::Kimi => {
            args.extend([
                OsString::from("--agent-file"),
                input.profile.as_os_str().to_owned(),
            ]);
            args.extend(["--output-format", "stream-json"].map(OsString::from));
        }
        NativeBinding::Antigravity => {
            args.extend(
                [
                    "--print",
                    "--input-format",
                    "stream-json",
                    "--output-format",
                    "stream-json",
                    "--agent",
                    input.name,
                ]
                .map(OsString::from),
            );
        }
        _ => return Err(io::ErrorKind::Unsupported.into()),
    }
    if let Some(model) = input.model {
        if model.is_empty() || model.len() > policy.wire.id_bytes {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        args.extend([
            OsString::from(if input.binding == NativeBinding::Kimi {
                "-m"
            } else {
                "--model"
            }),
            OsString::from(model),
        ]);
    }
    let stdin = match input.binding {
        NativeBinding::Codex => {
            args.push("-".into());
            Some(prompt.into_bytes().into())
        }
        NativeBinding::Kimi => {
            args.extend([OsString::from("-p"), OsString::from(prompt)]);
            None
        }
        NativeBinding::Cursor => {
            args.push(prompt.into());
            None
        }
        NativeBinding::Antigravity => Some(
            graphit_ai::cli_antigravity_wire::encode_antigravity_prompt(&prompt)
                .map_err(io::Error::other)?
                .into(),
        ),
        _ => Some(prompt.into_bytes().into()),
    };
    let paths = input
        .environment
        .iter()
        .find(|(key, _)| key == OsStr::new("PATH"))
        .map(|(_, value)| value);
    let program = which::which_in(input.program.as_os_str(), paths, input.cwd)
        .map_err(|cause| io::Error::new(io::ErrorKind::NotFound, cause))?;
    let request = Request {
        program,
        args,
        cwd: input.cwd.to_path_buf(),
        environment: input.environment,
        stdin,
        limits: policy.process,
    };
    let mut sink = Sink(recheck);
    let mut answer = None;
    let mut failure: Option<NativeFailure> = None;
    original.required_deadline()?;
    match input.binding {
        NativeBinding::Codex => {
            match CodexCompletionRun::new(original, input.model, &policy.wire, policy.completion) {
                Ok(mut run) => {
                    let result = cli_codex::run_codex(
                        &mut run,
                        request,
                        AttemptPurpose::Request,
                        None,
                        CodexStreamLimits {
                            stdout_bytes: policy.process.stdout_bytes,
                            stderr_bytes: policy.process.stderr_bytes,
                        },
                        &mut sink,
                    )
                    .await;
                    let receipt = match result {
                        Ok(receipt) => receipt,
                        Err(cause) => {
                            let parts = cause.into_parts();
                            failure = Some(match parts.cause {
                                Some(cause) => Box::new(cause),
                                None => Box::new(io::Error::other(format!(
                                    "Codex Role run: {:?}",
                                    parts.reason
                                ))),
                            });
                            parts.receipt
                        }
                    };
                    let parts = receipt.into_parts();
                    match parts.completion {
                        Some(CompletionOutcome::Answer(value)) if failure.is_none() => {
                            answer = Some(value.text().to_owned())
                        }
                        Some(CompletionOutcome::Failed(cause)) if failure.is_none() => {
                            failure = Some(Box::new(cause))
                        }
                        _ if failure.is_none() => {
                            failure =
                                Some(Box::new(io::Error::other("Codex Role returned no answer")))
                        }
                        _ => {}
                    }
                }
                Err(cause) => failure = Some(Box::new(cause)),
            }
        }
        NativeBinding::Claude => {
            let limits = StreamLimits {
                wire: policy.wire,
                stdout_bytes: policy.process.stdout_bytes,
                stderr_bytes: policy.process.stderr_bytes,
                frames: 65536,
                response_bytes: policy.completion.max_response_bytes,
            };
            match graphit_ai::cli_stream::run_stream::<cli_claude::Claude, _>(
                original, request, limits, &mut sink,
            )
            .await
            {
                Ok(receipt) => {
                    answer = receipt.answer().map(str::to_owned);
                }
                Err(cause) => {
                    failure = Some(Box::new(cause));
                }
            }
        }
        NativeBinding::Cursor => {
            let limits = StreamLimits {
                wire: policy.wire,
                stdout_bytes: policy.process.stdout_bytes,
                stderr_bytes: policy.process.stderr_bytes,
                frames: 65536,
                response_bytes: policy.completion.max_response_bytes,
            };
            match graphit_ai::cli_stream::run_stream::<cli_cursor::Cursor, _>(
                original, request, limits, &mut sink,
            )
            .await
            {
                Ok(receipt) => {
                    answer = receipt.answer().map(str::to_owned);
                }
                Err(cause) => {
                    failure = Some(Box::new(cause));
                }
            }
        }
        NativeBinding::Qwen => {
            let limits = StreamLimits {
                wire: policy.wire,
                stdout_bytes: policy.process.stdout_bytes,
                stderr_bytes: policy.process.stderr_bytes,
                frames: 65536,
                response_bytes: policy.completion.max_response_bytes,
            };
            match graphit_ai::cli_stream::run_stream::<cli_qwen::Qwen, _>(
                original, request, limits, &mut sink,
            )
            .await
            {
                Ok(receipt) => {
                    answer = receipt.answer().map(str::to_owned);
                }
                Err(cause) => {
                    failure = Some(Box::new(cause));
                }
            }
        }
        NativeBinding::Kimi => {
            let mut sink = KimiSink {
                answer: String::new(),
                response_bytes: policy.completion.max_response_bytes,
            };
            match cli_kimi_print::run_kimi_print(original, request, recheck, policy.wire, &mut sink)
                .await
            {
                Ok(_) => {
                    if !sink.answer.is_empty() {
                        answer = Some(sink.answer);
                    }
                }
                Err(cause) => {
                    failure = Some(Box::new(cause));
                }
            }
        }
        NativeBinding::Antigravity => {
            let limits = StreamLimits {
                wire: policy.wire,
                stdout_bytes: policy.process.stdout_bytes,
                stderr_bytes: policy.process.stderr_bytes,
                frames: 65536,
                response_bytes: policy.completion.max_response_bytes,
            };
            match graphit_ai::cli_stream::run_stream::<cli_antigravity::Antigravity, _>(
                original, request, limits, &mut sink,
            )
            .await
            {
                Ok(receipt) => {
                    answer = receipt.answer().map(str::to_owned);
                }
                Err(cause) => {
                    failure = Some(Box::new(cause));
                }
            }
        }
        _ => unreachable!("validated process Role binding"),
    }
    if answer.is_none() && failure.is_none() {
        failure = Some(Box::new(io::Error::other("native Role returned no answer")));
    }
    Ok(ProcessResult { answer, failure })
}
