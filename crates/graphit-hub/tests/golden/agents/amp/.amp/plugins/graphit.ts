// Managed by graphit. Edits are reported as conflicts by `graphit sync`.
import { execFile } from "node:child_process";

const COMMANDS = {
  "agent.start": [
    "graphit",
    "_session-hook",
    "--engine",
    "amp",
    "--event",
    "UserPromptSubmit",
    "--project-dir",
    "."
  ]
};
const TIMEOUT_MS = 30000;

// Runs one Graphit hook command and returns its text, or "" on any failure.
function graphitContext(event, cwd) {
  const argv = COMMANDS[event];
  if (!argv) return Promise.resolve("");
  return new Promise((resolve) => {
    const child = execFile(argv[0], argv.slice(1), { cwd, timeout: TIMEOUT_MS, maxBuffer: 1 << 20, windowsHide: true },
      (error, stdout) => resolve(error ? "" : String(stdout).trim()));
    // The hook reads a payload until end of input; a plugin sends none.
    child.stdin?.end();
  });
}

export default function (amp) {
  amp.on("agent.start", async (event) => {
    const text = await graphitContext("agent.start", event?.cwd ?? process.cwd());
    return text ? { message: text } : undefined;
  });
}
