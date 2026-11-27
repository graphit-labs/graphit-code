---
title: "Output Module Specification"
description: "Technical specification of the decoupled view/output layer: the Printer abstraction, view interfaces, formatters, structured output for CLI and MCP modes."
content-type: reference
audience: developers
keywords:
  - output
  - printer
  - view
  - formatter
  - decoupled rendering
prerequisites:
  - "docs/architecture/architecture_overview.md"
related:
  - "docs/specs/mcpstdio_module.md"
  - "docs/specs/daemon_module.md"
references:
  - target: {type: task, id: 4PRKDSQ5G7GNHKN9331J7HW2V5}
    relation: derived_from
  - target: {type: task, id: 506Y2MJDX343KCBYR1Z4XEWGHQ}
    relation: derived_from
  - target:
      type: session
      id: ses-c98a
    relation: relates_to
  - target:
      type: task
      id: tsk-de72
    relation: supports
  - target:
      type: task
      id: tsk-9e3d
    relation: supports
  - target:
      type: task
      id: tsk-b6eb
    relation: supports
  - target:
      type: task
      id: tsk-c8cd
    relation: supports
  - target:
      type: task
      id: tsk-24fc
    relation: supports
  - target:
      type: task
      id: tsk-c29b
    relation: supports
---

# Output Module Specification

Rust output separates structured encoding, terminal presentation, diagnostics,
file sinks and log-tail reads. Callers provide explicit authorized DTOs and
output destinations; protocol stdout is reserved for its transport.

## Rust structured output codec

`crates/graphit-core/src/structured_output.rs`, implemented under `tsk-de72`,
serializes an explicit `serde_json::Value` into a complete JSON or TOON document:

```rust
encode(&value, OutputFormat::Json, limits) // Result<EncodedDocument, OutputError>
```

`OutputFormat` has `Json` and `Toon`. `EncodedDocument` owns a private string and
format, with explicit `as_str()`, `format()`, `len()` and `is_empty()` accessors;
`into_string()` transfers the encoded buffer to its consumer without cloning it.
Length is UTF-8 bytes. Debug exposes format/byte count, not payload, and the
wrapper has no automatic Serialize. `OutputError` uses fixed categories
`InvalidLimits`, `Depth`, `Nodes`, `InputBytes`, `OutputBytes`, `Encoding` and
`Allocation`; Debug/Display contain no raw keys/values/backend messages.

### Explicit limits and deterministic values

`Limits` is required with no product Default: `max_depth` is 0–64,
`max_nodes` is at least one, and input/output byte budgets can be zero. Root
depth is zero; root, containers and scalar values each count as nodes, while
object keys do not. Keys still count toward input bytes. The input byte limit is
the exact compact JSON UTF-8 size, including quoting/escaping, numbers and
punctuation, counted without retaining a serialized input copy. Shape and input
size are checked before backend rendering or canonical key-reference allocation.
Over-limit input fails before rendering.

Objects are recursively sorted lexicographically by UTF-8 keys in both formats;
arrays preserve order. The adapter borrows the input Value and sorts references
per object, without adding a Graphit whole-tree clone or changing input. Presence
is complete: `false`, `0`, `null`, empty strings/arrays/objects are preserved.
Signed/unsigned 64-bit integers remain exact, including I64_MIN/U64_MAX; supported
finite nonintegral f64 values retain numeric precision. TOON integral floats and negative zero normalize to their numeric
value without rounding to two decimal places; number lexeme, sign bit and integer-versus-integral-float type are not
TOON data promises.

### Rendering and allocation boundaries

JSON is compact and uses a bounded, fallibly grown Vec writer. TOON uses the
published official `toon-format = "=0.6.1"` with default features disabled,
specification 4.1 defaults: comma delimiter and two-space indentation. Upstream renders
a complete String with intermediate tree/line allocations. Its output byte cap
is checked **after rendering**, before publication: it is a publication limit,
not a peak-memory cap. There is no streaming or all-allocation-fallible guarantee.
Preflight depth/nodes/input bytes bound the admitted document, not every transient
allocation or allocator overhead. An output-budget/encoding error returns no
partial document; there is no truncation or automatic JSON fallback.

Callers must build already-authorized, projected/redacted DTOs and own response
schema, pagination, envelope, notices/reminders and sink selection. Passing a raw
Value containing a secret can encode that secret; this codec does not discover
or redact secrets automatically. It does not query environment/TTY, log, select
MCP content blocks or implement terminal printer/progress behavior.

### MCP output selection

Structured Root, Role and Live MCP results use this codec with optional top-level
strict boolean `ai_optimized`. Omitted/`true` selects TOON in a text block without
a duplicate JSON `structuredContent`; `false` selects JSON for machine consumers.
The JSON-RPC transport, arguments, catalogue and schemas remain JSON, as do the
existing native HTTP/CLI JSON consumers. Root AST Source and SessionHook remain text.
ModuleSkill, Knowledge Source and Role Source encode their metadata envelopes
while preserving original content strings. See [MCP output and errors](mcpstdio_module.md#structured-output-and-errors).

These are representation choices, not query optimizations. Neither format is
promised to always use fewer model tokens; content and tokenizer affect the
result. Existing limits and projection/redaction duties remain unchanged.

An MCP formatting failure can follow a completed write. The tool reports a
bounded textual `isError` diagnostic (for example `completed; response_limit`),
without partial output, JSON fallback or rollback claims. Verify the stored
state before repeating a write. Invalid policies or bounds too small to carry
the diagnostic produce an internal protocol error with `tool_completed`,
`tool_reported_error` and `reason`; domain errors remain tool errors.

### Focal token measurements

Five synthetic, representative payload shapes were encoded with the Core codec
and counted with `tiktoken 0.12.0`, tokenizer `o200k_base`. The comparison counts
compact JSON payloads versus TOON text only, excluding the MCP envelope.

| Synthetic payload | JSON tokens | TOON tokens | Change |
| --- | ---: | ---: | ---: |
| Task query, 24 rows as arrays | 383 | 465 | +21.4% |
| AST, 24 homogeneous objects | 730 | 496 | −32.1% |
| Nested Memory result | 96 | 106 | +10.4% |
| Source envelope with text | 762 | 765 | +0.4% |
| Heterogeneous collection | 26 | 40 | +53.8% |

These focal measurements are not a general token-saving promise or a comparison
of model quality. Shape and tokenizer matter. Format selection remains explicit:
the encoder does not switch formats automatically to hide an increase.

An isolated SDK MCP client also measured actual responses from the installed Linux
Release on 2026-10-29, using the same tokenizer. It verified JSON/TOON data
equivalence before counting. Payload counts exclude MCP framing; result counts
encode the complete SDK `CallToolResult` as compact JSON, excluding JSON-RPC and
HTTP envelopes.

| Installed tool/sample | JSON payload | TOON payload | Payload change | JSON result | TOON result |
| --- | ---: | ---: | ---: | ---: | ---: |
| Task schema | 270 | 162 | −40.0% | 580 | 184 |
| AST module skill envelope | 3046 | 3045 | ≈0% | 6326 | 3277 |
| Task query, three `id`/`status` rows | 108 | 130 | +20.4% | 246 | 151 |

The full-result reduction includes removal of duplicate JSON: JSON mode retains
the existing text plus `structuredContent`, while TOON has one text document.
That reduction is distinct from compression by the TOON syntax itself. A client
may project MCP results differently before sending them to a model; these are
identified tokenizer measurements, not a promise about every client's context.

## Rust terminal presentation

`crates/graphit-core/src/terminal.rs` implements explicit terminal presentation.
The library does not install an implicit global logger, signal handler or scheduler.

### Explicit printer, modes and messages

`Printer<W>::new(writer, prefix, Options { mode, limits })` receives a
`Write + Send` destination, immutable bounded prefix and mandatory options:
`Mode::Plain`, `Mode::Silent` or `Mode::Terminal { columns: NonZeroU16, color }`.
No Default invents product limits. Clones share sink/state through Arc/Mutex;
separate printers stay independent. `resize` changes captured terminal columns
without an OS query. Debug/errors reveal no prefix/message/sink payload and
there is no automatic Serialize.

`print(Message)` supports every declarative variant:

| Message | Meaning |
| --- | --- |
| `Line { severity, text }` | Info, Success, Error, Warning or Running line |
| `Step { severity, text }` | Step line with an optional severity |
| `Detail { key, value }` | Semantic key/value detail |
| `KeyValue { key, value }` | Key/value line |
| `Count { amount, singular, plural }` | u64 count with caller-supplied labels, without inventing an English suffix |
| `Bullet(text)` | Bulleted line |
| `Header(text)` | Title block |
| `Blank` | Blank line |
| `Data(text)` | Exact raw content plus newline, without prefix/style |
| `Table { headers, rows }` | Two columns aligned by cells |

`write_data(text)` is a separate raw chunk channel with no appended newline.
Semantic fields escape C0/C1 controls, including NL/CR/tab/ESC, rather than
executing data as terminal controls. Data/write_data deliberately retain raw
characters; Plain does not remove caller-supplied ANSI on those channels. Safe
DTOs/redaction remain the caller's responsibility.

ANSI styling uses the existing semantic palette: green/bold success,
red/bold error, yellow/bold warning, cyan running, magenta values, bold headers
and BrightBlack tags/steps. Colors come from the user's terminal palette.
Plain retains symbols/text without generated color/motion; Silent performs no
sink Write/flush and creates no workers.

### Cursor, budgets and write failures

`progress(text)` rewrites one transient Terminal line; Plain appends history.
The full prefix/status/text/spinner frame is measured in Unicode cells and
truncated at grapheme boundaries to `columns - 1`, with an ellipsis when space
allows. Width one draws an empty frame. Clipped frames sum grapheme widths
conservatively, which can leave cells unused for contextual ligatures; they do
not split a cluster or wrap on the right margin. Combining, CJK and emoji/ZWJ
sequences use pinned Unicode libraries rather than rune-count approximations.
`end_progress` is idempotent. Ordinary messages and completion clear a transient
line first. After an unterminated raw stream chunk, a semantic message/progress
starts a newline boundary so it does not overwrite streamed output.

`Limits` provides input bytes, output bytes, table rows and active tasks. Tasks
must be at least one; other caps may be zero. Aggregate input/prefix where
applicable, row counts and rendered output are validated before the operation's
first write. Header/Table remain a complete operation under the same mutex
through write_all/flush, so clones/tasks do not interleave blocks.
The reusable output buffer is bounded by `max_output_bytes`; semantic-frame
scratch is bounded by `6 * max_input_bytes + 32`, with checked arithmetic and
fallible buffer/text reservations. Prefix and active task messages are bounded;
updates may hold old and new messages until swapping. Arc/std/allocator overhead
is additional, so this is not a universal peak-RSS/all-allocation-fallible claim.

`TerminalError` has fixed InvalidLimits/InputBytes/OutputBytes/TableRows/TaskLimit/
Allocation/Poisoned categories and I/O kind/OS code without raw messages.
Logical validation failures publish no bytes. A sink failure can follow a partial
write or failed flush; the library does not roll back or automatically retry the
whole operation. Callers choose recovery/exit policy, and explicit cleanup can
still be best-effort after an I/O failure. `Write` can block: I/O deadlines and
backpressure belong to the caller/adapter; this library promises no write timeout.

### Progress tasks and consumer driver

`start_task` returns a cloned owned `ProgressTask` within `max_tasks`. Plain
prints Running once; Terminal renders a frame. `update` changes bounded stored
text without printing. `tick` manually advances Terminal output and does no I/O
in Plain/Silent. The library owns no worker, timer or Tokio runtime. A caller's
single scheduler **must drive ticks before animation consumers cut over**;
manual ticks/tests do not prove an integrated idle animation.

`finish(Success|Failure|Cancelled, message)` accepts the first valid completion
across clones, clears progress and prints status/monotonic elapsed. Invalid
input/render limits leave the task open for a smaller retry. An I/O error after
completion begins closes lifecycle and does not retry status. Later finish,
update and tick calls are no-ops. Finish releases the active slot and message
allocation even on sink failure while handles remain retained; retained handles
still carry Arc overhead outside the active-task budget. The last Drop of an
unfinished task releases its slot and requests best-effort clearing only when
that task owns the visible cursor, without inventing success or closing others.
Task→Printer lock order avoids reverse acquisition.

Pins are `anstyle = "=1.0.14"` and `unicode-width = "=0.2.2"`, both with default
features disabled, plus `unicode-segmentation = "=1.13.3"`. No new transitive
packages were added transitively; metadata confirms 105 workspace packages and
empty features/dependencies for each new pin. The final Linux gate passed 166
entries (163 regular tests plus three compile-fail doctests), including three
private terminal tests and eleven public integration cases. Formatting/Clippy,
Windows GNU all-target compilation/Clippy and actual negative Git hooks passed.
The cases cover modes/variants, blocks/concurrency, short/partial I/O/flush
failures, limits, Unicode/control/raw channels, concurrent finish, retained
finished-handle payload release and Drop/retry behavior. Release measurements
used a counting/discard sink. Terminal-device performance and native platform
behavior require their own measurements.

## Runtime tracing

The CLI installs the existing `tracing_subscriber` global subscriber in
`crates/graphit-app/src/main.rs`. Its environment filter defaults to OFF and its
formatter writes to stderr without ANSI, including span NEW/CLOSE events.
Core emits `tracing` events and spans through that subscriber. The custom Core
JSONL collector and its private dispatch, budget and health-counter APIs have
been removed because they had no production consumer.
The retired scoped collector also encountered first-callsite caching loss in
`tracing-core` 0.1.36; removing it does not claim to repair that upstream behavior.

Artifact writes use the standard publication operations described in [Artifact installation](native_artifact_writer_request.md). Diagnostics do not grant authority.
