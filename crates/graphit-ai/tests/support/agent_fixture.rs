//! A fake agent CLI for the driver tests. It appends what it received (argv, chosen env,
//! stdin, ACP requests and permission answers) as JSON lines to `$FAKE_AGENT_LOG` and
//! answers in the format `$FAKE_AGENT` names: `acp`, `claude`, `codex`, `pi`, `models`
//! (a Codex model listing), `lines` (one model per line), `hang` or `fail`. `claude`
//! answers `$FAKE_AGENT_ANSWER` when it is set.
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

fn log(entry: Value) {
    if let Ok(path) = std::env::var("FAKE_AGENT_LOG") {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .expect("log");
        writeln!(file, "{entry}").expect("log write");
    }
}

fn out(value: Value) {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{value}").expect("stdout");
    stdout.flush().expect("flush");
}

pub fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    log(json!({
        "args": args,
        "cwd": std::env::current_dir().ok(),
        "trust": std::env::var("KIMI_CODE_TRUST_WORKSPACE").ok(),
    }));
    match std::env::var("FAKE_AGENT").unwrap_or_default().as_str() {
        "acp" => acp(),
        "claude" => claude(),
        "codex" => codex(),
        "pi" => pi(),
        "models" => out(json!({"models": [
            {"slug": "gpt-a", "display_name": "GPT A", "visibility": "list"},
            {"slug": "gpt-hidden", "display_name": "Hidden", "visibility": "hide"},
        ]})),
        "lines" => println!("openai/gpt-a\nanthropic/sonnet"),
        "hang" => std::thread::sleep(std::time::Duration::from_secs(60)),
        "fail" => {
            eprintln!("not signed in: run the agent's login first");
            std::process::exit(3);
        }
        _ => std::process::exit(2),
    }
}

fn stdin() -> String {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input).expect("stdin");
    log(json!({ "stdin": input }));
    input
}

fn claude() {
    let prompt = stdin();
    let answer = std::env::var("FAKE_AGENT_ANSWER")
        .unwrap_or_else(|_| format!("answer to {}", prompt.trim()));
    out(json!({"type": "system", "subtype": "init", "session_id": "c-1"}));
    out(
        json!({"type": "assistant", "parent_tool_use_id": null, "message": {"content": [
            {"type": "thinking", "thinking": "look it up"},
            {"type": "tool_use", "id": "t1", "name": "mcp__graphit__ast_search", "input": {"query": "x"}},
        ]}}),
    );
    out(
        json!({"type": "assistant", "parent_tool_use_id": "t9", "message": {"content": [
            {"type": "text", "text": "subagent noise"},
        ]}}),
    );
    out(
        json!({"type": "user", "parent_tool_use_id": null, "message": {"content": [
            {"type": "tool_result", "tool_use_id": "t1", "content": "found", "is_error": false},
        ]}}),
    );
    println!("not json: a banner line");
    out(
        json!({"type": "assistant", "parent_tool_use_id": null, "message": {"content": [
            {"type": "text", "text": answer},
        ]}}),
    );
    out(
        json!({"type": "result", "subtype": "success", "is_error": false,
        "result": answer, "session_id": "c-1"}),
    );
}

fn codex() {
    let prompt = stdin();
    out(json!({"type": "thread.started", "thread_id": "x-1"}));
    out(json!({"type": "turn.started"}));
    // Codex reports a dropped connection as an error and then carries on.
    out(json!({"type": "error", "message": "Reconnecting... 2/5"}));
    out(
        json!({"type": "item.started", "item": {"id": "i1", "type": "mcp_tool_call", "server": "graphit", "tool": "memory_search", "arguments": {"text": "y"}}}),
    );
    out(
        json!({"type": "item.completed", "item": {"id": "i1", "type": "mcp_tool_call", "result": {"content": []}, "error": null}}),
    );
    out(
        json!({"type": "item.completed", "item": {"id": "i2", "type": "agent_message", "text": "draft"}}),
    );
    if prompt.contains("fail") {
        out(json!({"type": "turn.failed", "error": {"message": "model unavailable"}}));
        std::process::exit(1);
    }
    out(
        json!({"type": "item.completed", "item": {"id": "i3", "type": "agent_message", "text": "final"}}),
    );
    out(json!({"type": "turn.completed", "usage": {"input_tokens": 1}}));
}

fn pi() {
    out(json!({"type": "session", "version": 3, "id": "p-1", "cwd": "/"}));
    out(
        json!({"type": "message_update", "assistantMessageEvent": {"type": "text_delta", "delta": "he"}}),
    );
    out(
        json!({"type": "tool_execution_start", "toolCallId": "k", "toolName": "read", "args": {"path": "a"}}),
    );
    out(
        json!({"type": "tool_execution_end", "toolCallId": "k", "result": "text", "isError": false}),
    );
    out(
        json!({"type": "message_update", "assistantMessageEvent": {"type": "text_delta", "delta": "llo"}}),
    );
    out(json!({"type": "agent_end", "messages": []}));
}

/// A minimal ACP agent: one session with a model option and ask/agent modes. A prompt sends
/// text, an edit tool call and a Graphit tool call that each ask for permission.
fn acp() {
    let input = io::stdin();
    let mut lines = input.lock().lines();
    // `$FAKE_AGENT_MODEL` adds one more model to the offer.
    let mut offered = vec![
        json!({"value": "fast", "name": "Fast"}),
        json!({"value": "deep", "name": "Deep"}),
    ];
    if let Ok(extra) = std::env::var("FAKE_AGENT_MODEL") {
        offered.push(json!({"value": extra, "name": extra}));
    }
    let options = json!([{
        "id": "model", "name": "Model", "category": "model", "type": "select",
        "currentValue": "fast",
        "options": offered,
    }]);
    let modes = json!({"currentModeId": "agent", "availableModes": [
        {"id": "agent", "name": "Agent"}, {"id": "ask", "name": "Ask"}]});
    let mut next_request = 100;
    while let Some(Ok(line)) = lines.next() {
        let message: Value = serde_json::from_str(&line).expect("json-rpc");
        let id = message["id"].clone();
        let method = message["method"].as_str().unwrap_or_default().to_owned();
        let params = message["params"].clone();
        log(json!({ "method": method, "params": params }));
        let reply = |result: Value| out(json!({"jsonrpc": "2.0", "id": id, "result": result}));
        let update = |session: &Value, update: Value| {
            out(json!({"jsonrpc": "2.0", "method": "session/update",
                "params": {"sessionId": session, "update": update}}))
        };
        match method.as_str() {
            "initialize" => reply(json!({"protocolVersion": 1,
                "agentCapabilities": {"loadSession": true}})),
            "session/new" => {
                reply(json!({"sessionId": "s-1", "modes": modes, "configOptions": options}))
            }
            "session/load" => {
                update(
                    &params["sessionId"],
                    json!({"sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "replayed history"}}),
                );
                reply(json!({"modes": modes, "configOptions": options}));
            }
            "session/set_config_option" => reply(json!({"configOptions": options})),
            "session/set_mode" => reply(json!({})),
            "session/prompt" => {
                let session = params["sessionId"].clone();
                let text = params["prompt"][0]["text"].as_str().unwrap_or_default();
                if text.contains("refuse") {
                    out(json!({"jsonrpc": "2.0", "id": id,
                        "error": {"code": -32000, "message": "authentication required"}}));
                    continue;
                }
                update(
                    &session,
                    json!({"sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "Hello "}}),
                );
                for (call, kind, title) in [
                    ("e1", "edit", "Edit main.rs"),
                    ("g1", "other", "mcp__graphit__ast_search"),
                ] {
                    update(
                        &session,
                        json!({"sessionUpdate": "tool_call", "toolCallId": call,
                        "title": title, "kind": kind, "status": "pending", "rawInput": {"q": 1}}),
                    );
                    out(json!({"jsonrpc": "2.0", "id": next_request,
                        "method": "session/request_permission", "params": {
                        "sessionId": session,
                        "toolCall": {"toolCallId": call, "kind": kind, "title": title},
                        "options": [
                            {"optionId": "yes", "name": "Allow", "kind": "allow_once"},
                            {"optionId": "no", "name": "Reject", "kind": "reject_once"}]}}));
                    next_request += 1;
                    // Read until the client's answer arrives.
                    while let Some(Ok(answer)) = lines.next() {
                        let answer: Value = serde_json::from_str(&answer).expect("answer");
                        if answer.get("result").is_some() || answer.get("error").is_some() {
                            log(json!({ "permission": call, "answer": answer["result"] }));
                            break;
                        }
                    }
                    let status = if call == "g1" { "completed" } else { "failed" };
                    update(
                        &session,
                        json!({"sessionUpdate": "tool_call_update",
                        "toolCallId": call, "status": status, "rawOutput": {"ok": call == "g1"}}),
                    );
                }
                update(
                    &session,
                    json!({"sessionUpdate": "agent_thought_chunk",
                    "content": {"type": "text", "text": "thinking"}}),
                );
                update(
                    &session,
                    json!({"sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "world"}}),
                );
                reply(json!({"stopReason": "end_turn"}));
            }
            _ if !id.is_null() => out(json!({"jsonrpc": "2.0", "id": id,
                "error": {"code": -32601, "message": "unknown method"}})),
            _ => {}
        }
    }
}
