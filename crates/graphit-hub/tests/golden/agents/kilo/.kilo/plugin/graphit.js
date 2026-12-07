// Managed by graphit. Edits are reported as conflicts by `graphit sync`.
import { execFile } from "node:child_process";

const COMMANDS = {
  "experimental.chat.system.transform": [
    "graphit",
    "_session-hook",
    "--engine",
    "kilo",
    "--event",
    "SystemTransform",
    "--project-dir",
    "."
  ],
  "experimental.session.compacting": [
    "graphit",
    "_session-hook",
    "--engine",
    "kilo",
    "--event",
    "SessionCompacting",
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

export const GraphitPlugin = async ({ directory }) => ({
  "experimental.chat.system.transform": async (_input, output) => {
    const text = await graphitContext("experimental.chat.system.transform", directory);
    if (text && Array.isArray(output.system)) output.system.push(text);
  },
  "experimental.session.compacting": async (_input, output) => {
    const text = await graphitContext("experimental.session.compacting", directory);
    if (text && Array.isArray(output.context)) output.context.push(text);
  },
});
export default GraphitPlugin;
