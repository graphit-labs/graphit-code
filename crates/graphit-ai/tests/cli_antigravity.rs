use crate::cli_control as control;
use crate::cli_harness::*;
use graphit_ai::{cli_antigravity::*, cli_antigravity_wire::*, cli_stream::*};
use graphit_core::{file_io::SnapshotContext, file_lock::Cancellation};
use graphit_process::{PipeEnd, SinkFailure};
use std::{
    net::TcpListener,
    sync::Arc,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tokio::net::TcpStream;
// Test-control ACK per write, including writes that contain no complete frame.

const INIT: &[u8] = br#"{"event":"init","conversation_id":"session","init":{"cwd":"/captured","tools":["view_file"],"permission_mode":"request-review","model":"observed"}}"#;
const USER: &[u8] = br#"{"event":"step_update","step_update":{"conversation_id":"session","step_index":0,"state":"DONE","step_type":"user_input"}}"#;
const MESSAGE: &[u8] = br#"{"event":"step_update","step_update":{"conversation_id":"session","step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"native progress \u00e9\ud83d\ude00"}}"#;
const TOOL: &[u8] = br#"{"event":"step_update","step_update":{"conversation_id":"session","step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"view_file","tool_info":{"parameters":{"big":9007199254740993,"ratio":1e-4,"unicode":"\u0061"}}}}"#;
const TOOL_END: &[u8] = br#"{"event":"step_update","step_update":{"conversation_id":"session","step_index":2,"state":"DONE","step_type":"tool","tool_name":"view_file","tool_info":{"output":"observed"}}}"#;
const END: &[u8] = br#"{"event":"result","result":{"conversation_id":"session","status":"SUCCESS","response":"FINAL","duration_seconds":8.25,"num_turns":1,"usage":{"input_tokens":9,"output_tokens":2,"thinking_tokens":1,"cache_read_tokens":4,"total_tokens":11}}}"#;
fn limits() -> StreamLimits {
    StreamLimits {
        wire: StreamWireLimits {
            frame_bytes: 8192,
            depth: 16,
            nodes: 1000,
            fields: 1000,
            array_items: 1000,
            string_bytes: 8192,
            decoded_string_bytes: 8192,
            id_bytes: 256,
        },
        stdout_bytes: 32768,
        stderr_bytes: 32768,
        frames: 32,
        response_bytes: 8192,
    }
}
struct Sink<'n> {
    original: &'n SnapshotContext,
    seen: Vec<String>,
    listener: Option<TcpListener>,
    peer: Option<TcpStream>,
    backpressure: bool,
    pending_on: Option<&'static str>,
    started: Option<Arc<tokio::sync::Notify>>,
    dropped: usize,
    cancel_result: bool,
}
impl<'n> Sink<'n> {
    fn new(original: &'n SnapshotContext) -> Self {
        Self {
            original,
            seen: Vec::new(),
            listener: None,
            peer: None,
            backpressure: false,
            pending_on: None,
            started: None,
            dropped: 0,
            cancel_result: false,
        }
    }
}
impl StreamSink<Antigravity> for Sink<'_> {
    async fn push<'a, 'e>(
        &'a mut self,
        event: &'a AntigravityEvent<'e>,
        original: &'a SnapshotContext,
    ) -> Result<(), SinkFailure> {
        assert!(std::ptr::eq(original, self.original));
        let result = matches!(event.data, AntigravityEventData::Result(_));
        if self.pending_on == Some("any") || (self.pending_on == Some("result") && result) {
            struct OnDrop<'a>(&'a mut usize);
            impl Drop for OnDrop<'_> {
                fn drop(&mut self) {
                    *self.0 += 1;
                }
            }
            let _guard = OnDrop(&mut self.dropped);
            if let Some(n) = &self.started {
                n.notify_one();
            }
            std::future::pending::<()>().await;
        }
        self.seen.push(event.native.get().to_owned());
        if let Some(l) = &self.listener {
            if self.peer.is_none() {
                self.peer = Some(peer(l, original).await);
            }
            let p = self.peer.as_mut().unwrap();
            assert_eq!(read_byte(p, original).await, Some(b'L'));
            if self.seen.len() == 1 {
                // Confirm this completed pipe write is still held by its ACK.
                control::command(p, original, b'P').await.unwrap();
                assert_eq!(read_byte(p, original).await, Some(b'W'));
                self.backpressure = true;
            }
            ack(p, original).await;
        }
        if result && self.cancel_result {
            original.cancellation().cancel();
        }
        Ok(())
    }
}
// Test-control ACK, tolerant of the real child being terminated by an invalid frame.
#[tokio::test]
async fn native_complete_messages_before_exit_preserve_tool_lexemes_and_backpressure() {
    let dir = TempDir::new().unwrap();
    let host = Host::new().await;
    let c = original();
    let mut sink = Sink::new(&c);
    sink.listener = Some(socket());
    let writes = [
        line(INIT),
        line(USER),
        line(MESSAGE),
        line(TOOL),
        line(TOOL_END),
        line(END),
    ];
    let req = sequence(
        dir.path(),
        sink.listener.as_ref().unwrap(),
        0,
        &writes
            .iter()
            .map(|v| (true, v.as_slice()))
            .collect::<Vec<_>>(),
    );
    let mut result = run_stream::<Antigravity, _>(&c, &host.host, req, limits(), &mut sink).await;
    let r = result.as_ref().unwrap();
    assert!(sink.backpressure);
    assert_eq!(sink.seen.len(), 6);
    assert_eq!(r.known_events(), 6);
    assert_eq!(r.answer(), Some("FINAL"));
    assert_eq!(sink.seen[3], std::str::from_utf8(TOOL).unwrap());
    assert!(
        sink.seen[3].contains("9007199254740993")
            && sink.seen[3].contains("1e-4")
            && sink.seen[3].contains("\\u0061")
    );
    assert_eq!(
        r.native_result_json(),
        Some(std::str::from_utf8(END).unwrap())
    );
    assert_eq!(
        r.observed_init().unwrap().model.as_deref(),
        Some("observed")
    );
    let native: serde_json::Value = serde_json::from_str(r.native_result_json().unwrap()).unwrap();
    assert_eq!(native["result"]["duration_seconds"], 8.25);
    assert_eq!(native["result"]["usage"]["input_tokens"], 9);
    let debug = format!("{r:?}");
    assert!(!debug.contains("FINAL") && !debug.contains("session"));
    host.finish(&mut result).await;
}
#[tokio::test]
async fn split_crlf_unknown_json_and_final_unterminated_frame_wait_for_native_eof() {
    let dir = TempDir::new().unwrap();
    let host = Host::new().await;
    let c = original();
    let l = socket();
    let mut bytes = br#"{"event":"future","payload":{"big":9007199254740993,"n":1e-4}}"#.to_vec();
    bytes.extend(b"\r\n");
    bytes.extend(INIT);
    bytes.extend(b"\r\n");
    bytes.extend(MESSAGE);
    bytes.extend(b"\r\n");
    bytes.extend(END);
    // The existing native fixture accepts at most 32 controlled writes.
    // Force a split between CR and LF, then split the remaining JSON bytes.
    let first_cr = bytes.iter().position(|&b| b == b'\r').unwrap() + 1;
    let mut writes = vec![(true, &bytes[..first_cr])];
    writes.extend(bytes[first_cr..].chunks(31).map(|b| (true, b)));
    assert!(writes.len() <= 32);
    let req = sequence(dir.path(), &l, 0, &writes);
    let mut sink = Sink::new(&c);
    let (mut result, ()) = tokio::join!(
        run_stream::<Antigravity, _>(&c, &host.host, req, limits(), &mut sink),
        drive(&l, &c, writes.len())
    );
    let r = result.as_ref().unwrap();
    assert_eq!(r.frames(), 4);
    assert_eq!(r.known_events(), 3);
    assert_eq!(r.answer(), Some("FINAL"));
    let p = r.process().unwrap().as_ref().unwrap();
    assert_eq!(p.pipes.stdout, PipeEnd::Eof);
    assert_eq!(p.pipes.stderr, PipeEnd::Eof);
    host.finish(&mut result).await;
}
#[tokio::test]
async fn missing_mismatched_error_duplicate_and_unknown_after_terminal_never_answer() {
    let other = String::from_utf8(END.to_vec())
        .unwrap()
        .replace("\"session\"", "\"other\"")
        .into_bytes();
    let failed = String::from_utf8(END.to_vec())
        .unwrap()
        .replace("\"status\":\"SUCCESS\"", "\"status\":\"ERROR\"")
        .into_bytes();
    let cases = [
        (transcript(&[INIT, MESSAGE]), "MissingResult"),
        (transcript(&[INIT, &other]), "State"),
        (transcript(&[INIT, END, END]), "State"),
        (
            transcript(&[INIT, END, br#"{"event":"future","extra":{"lex":1e-4}}"#]),
            "State",
        ),
        (transcript(&[INIT, END, MESSAGE]), "State"),
        (transcript(&[END]), "State"),
        (transcript(&[INIT, &failed]), "Provider"),
    ];
    for (bytes, reason) in cases {
        let dir = TempDir::new().unwrap();
        let host = Host::new().await;
        let c = original();
        let l = socket();
        let mut sink = Sink::new(&c);
        let req = raw(dir.path(), &l, true, &bytes);
        let (mut result, ()) = tokio::join!(
            run_stream::<Antigravity, _>(&c, &host.host, req, limits(), &mut sink),
            release(&l, 1)
        );
        let e = result.as_ref().unwrap_err();
        assert_eq!(format!("{:?}", e.reason()), reason);
        assert_eq!(e.receipt().answer(), None);
        assert_eq!(e.receipt().native_result_json(), None);
        host.finish(&mut result).await;
    }
}
#[tokio::test]
async fn schema_and_concrete_output_response_json_limits_preserve_native_custody() {
    let mut response = limits();
    response.response_bytes = 2;
    let mut frames = limits();
    frames.frames = 1;
    let mut stdout = limits();
    stdout.stdout_bytes = 1;
    let mut stderr = limits();
    stderr.stderr_bytes = 1;
    let mut frame = limits();
    frame.wire.frame_bytes = 20;
    let mut nodes = limits();
    nodes.wire.nodes = 1;
    let mut fields = limits();
    fields.wire.fields = 1;
    let bytes = transcript(&[INIT, END]);
    for (out,data,cap,reason) in [
        (true,bytes.as_slice(),response,"ResponseLimit"),
        (true,bytes.as_slice(),frames,"FrameLimit"),
        (true,bytes.as_slice(),stdout,"StdoutLimit"),
        (false,b"native stderr".as_slice(),stderr,"StderrLimit"),
        (true,bytes.as_slice(),frame,"FrameLimit"),
        (true,bytes.as_slice(),nodes,"Wire"),
        (true,bytes.as_slice(),fields,"Wire"),
        (true,br#"{"event":"init","conversation_id":null,"init":{}}"#.as_slice(),limits(),"Wire"),
        (true,br#"{"event":"init","event":"init","conversation_id":"session","init":{}}"#.as_slice(),limits(),"Wire"),
        (true,br#"{"event":"step_update","step_update":{"conversation_id":"session","step_index":-1,"state":"DONE","step_type":"tool"}}"#.as_slice(),limits(),"Wire"),
    ]{
        let dir=TempDir::new().unwrap();let host=Host::new().await;let c=original();let l=socket();let mut sink=Sink::new(&c);
        let req=raw(dir.path(),&l,out,data);
        let(mut result,())=tokio::join!(run_stream::<Antigravity, _>(&c,&host.host,req,cap,&mut sink),release(&l,1));
        let e=result.as_ref().unwrap_err();assert_eq!(format!("{:?}",e.reason()),reason);
        assert!(e.receipt().answer().is_none());assert!(e.receipt().process().is_some());
        host.finish(&mut result).await;
    }
    let dir = TempDir::new().unwrap();
    let host = Host::new().await;
    let c = original();
    let l = socket();
    let mut sink = Sink::new(&c);
    let mut policy = limits();
    policy.frames = 0;
    let mut result = run_stream::<Antigravity, _>(
        &c,
        &host.host,
        raw(dir.path(), &l, true, INIT),
        policy,
        &mut sink,
    )
    .await;
    assert!(matches!(
        result.as_ref().unwrap_err().reason(),
        StreamReason::Policy
    ));
    assert!(result.as_ref().unwrap_err().receipt().process().is_none());
    host.finish(&mut result).await;
}
#[tokio::test]
async fn pending_native_progress_cancel_and_real_deadline_keep_cleanup_and_original() {
    for deadline in [false, true] {
        let dir = TempDir::new().unwrap();
        let host = Host::new().await;
        let c = Arc::new(SnapshotContext::new(
            Instant::now()
                + if deadline {
                    Duration::from_millis(500)
                } else {
                    Duration::from_secs(3)
                },
            Cancellation::default(),
        ));
        let l = socket();
        let mut sink = Sink::new(&c);
        sink.pending_on = Some("any");
        let started = Arc::new(tokio::sync::Notify::new());
        sink.started = Some(Arc::clone(&started));
        let req = raw(dir.path(), &l, true, &line(INIT));
        let cancel = async {
            started.notified().await;
            if !deadline {
                c.cancellation().cancel();
            }
        };
        let (mut result, ()) = tokio::join!(
            run_stream::<Antigravity, _>(&c, &host.host, req, limits(), &mut sink),
            cancel
        );
        assert!(result.is_err());
        assert_eq!(sink.dropped, 1);
        assert!(sink.seen.is_empty());
        assert!(result.as_ref().unwrap_err().receipt().answer().is_none());
        host.finish(&mut result).await;
    }
}
#[tokio::test]
async fn final_eof_callback_cancel_is_observed_once_and_never_becomes_answer() {
    let dir = TempDir::new().unwrap();
    let host = Host::new().await;
    let c = original();
    let l = socket();
    let mut sink = Sink::new(&c);
    sink.pending_on = Some("result");
    let started = Arc::new(tokio::sync::Notify::new());
    sink.started = Some(Arc::clone(&started));
    let mut bytes = line(INIT);
    bytes.extend(END);
    let req = raw(dir.path(), &l, true, &bytes);
    let cancel = async {
        started.notified().await;
        c.cancellation().cancel();
    };
    let (mut result, (), ()) = tokio::join!(
        run_stream::<Antigravity, _>(&c, &host.host, req, limits(), &mut sink),
        release(&l, 1),
        cancel
    );
    assert!(result.is_err());
    assert_eq!(sink.dropped, 1);
    assert_eq!(sink.seen.len(), 1);
    let r = result.as_ref().unwrap_err().receipt();
    assert!(r.answer().is_none() && r.native_result_json().is_none());
    host.finish(&mut result).await;
}
#[tokio::test]
async fn native_nonzero_and_cancellation_at_terminal_cannot_promote_result() {
    for cancelled in [false, true] {
        let dir = TempDir::new().unwrap();
        let host = Host::new().await;
        let c = original();
        let l = socket();
        let mut sink = Sink::new(&c);
        sink.cancel_result = cancelled;
        let bytes = transcript(&[INIT, END]);
        let req = sequence(
            dir.path(),
            &l,
            if cancelled { 0 } else { 13 },
            &[(true, bytes.as_slice())],
        );
        let (mut result, ()) = tokio::join!(
            run_stream::<Antigravity, _>(&c, &host.host, req, limits(), &mut sink),
            release(&l, 1)
        );
        assert!(result.is_err());
        let r = result.as_ref().unwrap_err().receipt();
        assert!(r.answer().is_none() && r.native_result_json().is_none());
        if !cancelled {
            assert!(matches!(
                result.as_ref().unwrap_err().reason(),
                StreamReason::NonzeroExit
            ));
        }
        host.finish(&mut result).await;
    }
}
