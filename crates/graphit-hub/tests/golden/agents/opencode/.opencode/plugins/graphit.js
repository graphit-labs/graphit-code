// Managed by graphit. Edits are reported as conflicts by `graphit sync`.
import { execFile } from "node:child_process";

const COMMANDS = {
  "context": [
    "graphit",
    "_session-hook",
    "--engine",
    "opencode",
    "--event",
    "SystemTransform",
    "--project-dir",
    "."
  ],
  "compaction": [
    "graphit",
    "_session-hook",
    "--engine",
    "opencode",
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

const cache = new Map();
async function cached(event, session, cwd) {
  const key = `${event}:${session}`;
  const hit = cache.get(key);
  if (hit && Date.now() - hit.at < 30000) return hit.text;
  const text = await graphitContext(event, cwd);
  cache.set(key, { at: Date.now(), text });
  return text;
}

export default {
  id: "graphit",
  async setup(ctx) {
    const cwd = ctx.location?.directory ?? process.cwd();
    const push = (event) => async (input) => {
      const text = await cached(event, input.sessionID, cwd);
      if (text && Array.isArray(input.system)) input.system.push({ type: "text", text });
    };
    const registrations = [
      await ctx.session.hook("context", push("context")),
      await ctx.session.hook("compaction", push("compaction")),
    ];
    return async () => { await Promise.all(registrations.map((r) => r.dispose())); };
  },
};
