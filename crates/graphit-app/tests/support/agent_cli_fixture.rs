//! The fake agent CLI of the driver tests, built for the App tests: it records what it was
//! given and answers as an ACP agent or a JSONL agent (see the graphit-ai original).
#[path = "../../../graphit-ai/tests/support/agent_fixture.rs"]
mod fixture;

fn main() {
    fixture::main();
}
