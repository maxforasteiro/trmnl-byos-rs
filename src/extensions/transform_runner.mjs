// Sandboxed JavaScript runner for polled-data transforms (see src/extensions/transform.rs).
// Started as: node --permission --disallow-code-generation-from-strings --no-addons --max-old-space-size=N -
//   (script on stdin is NOT used; it is passed with --eval) with an empty environment and a hard kill by the parent.
// stdin: one JSON document {"code": "<user script>", "input": <payload>, "timeout": <ms>}
// stdout: one JSON line {"ok": true, "output": "<JSON string>"} or {"ok": false, "error": "..."}
// User code runs in a fresh node:vm context with a null-prototype global: no process, require, import(), fetch or
// timers, and eval/Function/WebAssembly code generation disabled. Only strings cross the realm boundary.
import vm from 'node:vm';

const chunks = [];
for await (const c of process.stdin) chunks.push(c);
const { code, input, timeout } = JSON.parse(Buffer.concat(chunks).toString('utf8'));

const done = (m) => process.stdout.write(JSON.stringify(m) + '\n', () => process.exit(0));
const ctx = vm.createContext(Object.create(null), { codeGeneration: { strings: false, wasm: false } });
const opts = { timeout, displayErrors: false };

const user = code
  .replace(/^([ \t]*)export\s+default\s+/gm, '$1module.exports = ')
  .replace(/^[ \t]*export\s*\{[^}]*\}\s*;?/gm, '')
  .replace(/^([ \t]*)export\s+(?=(?:async\s+)?function\b|const\b|let\b|var\b|class\b)/gm, '$1');

// Everything the user can throw is converted to a string inside the context.
const script = `var module = { exports: undefined }, __fn, __err;
try {${user}
;__fn = typeof run === 'function' ? run : typeof transform === 'function' ? transform : typeof module.exports === 'function' ? module.exports : undefined;
} catch (e) { try { __err = String(e && e.message || e); } catch (_) { __err = 'error'; } }
var __out = __err !== undefined ? Promise.resolve({ e: __err })
  : typeof __fn !== 'function' ? Promise.resolve({ e: 'Define a function named run (or transform)' })
  : (async () => ({ v: JSON.stringify(await __fn(JSON.parse(__input))) }))().catch((e) => { try { return { e: String(e && e.message || e) }; } catch (_) { return { e: 'error' }; } });
__out;`;

try {
  ctx.__input = JSON.stringify(input);
  const pending = vm.runInContext(script, ctx, opts);
  const timer = new Promise((_, rej) => setTimeout(() => rej(new Error(`Transform timed out after ${timeout} ms`)), timeout));
  const r = await Promise.race([pending, timer]);
  const [e, v] = [r.e, r.v];
  if (typeof e === 'string') done({ ok: false, error: e });
  else if (typeof v !== 'string') done({ ok: false, error: 'Transform must return JSON-serializable data' });
  else done({ ok: true, output: v });
} catch (e) {
  done({ ok: false, error: e instanceof Error ? e.message : 'Transform failed' });
}
