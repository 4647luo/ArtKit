// Live driver for the ArtKit Color Picker "software link" RPCs.
// Spawns the real plugin backend over stdio and runs one command sequence.
//
// Usage: node scripts/link-live.mjs <command> [args...] [--data <dir>]
//   status
//   diag
//   poll
//   settings [json]
//   read <adapter>
//   write <adapter|all> <#hex> [slot] [--transparent]
//   connect <adapter> [json]
//   disconnect <adapter>
//   ps-install | ps-uninstall | ps-focus [pid]
//   krita-install | krita-uninstall
//   auto [json]     — picker.begin + picker.commit and print the autoApply outcome
//                     (json: { "foregroundPid": 1234, "autoApply": true, "x": 60, "y": 60 })
//   csp-pair <url> | csp-unpair
//   sai2-record <json>
//
// Default data dir: <repo>/target/link-live-data (persisted across runs so the
// CSP paired session and settings survive, mirroring a real install).
import { spawn } from "node:child_process";
import { existsSync, mkdirSync } from "node:fs";
import path from "node:path";
import process from "node:process";

const root = path.resolve(import.meta.dirname, "..");
const exe = process.env.ARTKIT_CP_EXE || path.join(root, "target", "debug", "artkit-plugin-color-picker.exe");
const argv = process.argv.slice(2);
let dataDir = path.join(root, "target", "link-live-data");
const di = argv.indexOf("--data");
if (di >= 0) {
  dataDir = argv[di + 1];
  argv.splice(di, 2);
}
if (!existsSync(dataDir)) mkdirSync(dataDir, { recursive: true });

const proc = spawn(exe, ["--stdio", "--data-dir", dataDir], { stdio: ["pipe", "pipe", "pipe"] });
let buf = "";
const waiters = new Map();
let stderr = "";
proc.stderr.on("data", (d) => (stderr += d.toString()));
proc.stdout.on("data", (d) => {
  buf += d.toString();
  let i;
  while ((i = buf.indexOf("\n")) >= 0) {
    const line = buf.slice(0, i).trim();
    buf = buf.slice(i + 1);
    if (!line) continue;
    let msg;
    try {
      msg = JSON.parse(line);
    } catch {
      continue;
    }
    if (msg.id != null && waiters.has(msg.id)) {
      const w = waiters.get(msg.id);
      waiters.delete(msg.id);
      w(msg);
    } else if (msg.event) {
      if (process.env.LINK_LIVE_VERBOSE) console.error("event:", msg.event, JSON.stringify(msg.data).slice(0, 400));
    }
  }
});
let seq = 1;
function call(method, params = {}, timeoutMs = 30000) {
  const id = seq++;
  return new Promise((resolve) => {
    const t = setTimeout(() => {
      waiters.delete(id);
      resolve({ error: { message: `${method} timeout` } });
    }, timeoutMs);
    waiters.set(id, (msg) => {
      clearTimeout(t);
      resolve(msg);
    });
    proc.stdin.write(JSON.stringify({ id, method, params }) + "\n");
  });
}
const print = (label, res) => {
  const text = res.error ? `ERROR: ${res.error.message || JSON.stringify(res.error)}` : JSON.stringify(res.result, null, 1);
  console.log(`--- ${label} ---\n${text}`);
};
const [cmd, ...rest] = argv;
let code = 0;
try {
  // Always activate first like the host does.
  await call("lifecycle.activate", {});
  switch (cmd) {
    case "status":
      print("software.status", await call("software.status"));
      break;
    case "diag":
      print("software.diagnostics", await call("software.diagnostics"));
      break;
    case "poll":
      print("software.poll", await call("software.poll"));
      break;
    case "settings":
      print("software.settings.set", await call("software.settings.set", rest[0] ? JSON.parse(rest[0]) : {}));
      break;
    case "read":
      print(`software.read ${rest[0]}`, await call("software.read", { adapter: rest[0] }));
      break;
    case "write": {
      const adapter = rest[0];
      const color = rest[1];
      const slot = rest[2] && !rest[2].startsWith("--") ? rest[2] : "fg";
      const transparent = rest.includes("--transparent");
      const targets = adapter === "all" ? undefined : [adapter];
      print(`software.write ${adapter} ${color} ${slot}`, await call("software.write", { targets, color, slot, transparent }));
      break;
    }
    case "connect":
      print(`software.connect ${rest[0]}`, await call("software.connect", { adapter: rest[0], ...(rest[1] ? JSON.parse(rest[1]) : {}) }));
      break;
    case "disconnect":
      print(`software.disconnect ${rest[0]}`, await call("software.disconnect", { adapter: rest[0] }));
      break;
    case "ps-install":
      print("software.ps.install", await call("software.ps.install"));
      break;
    case "ps-uninstall":
      print("software.ps.uninstall", await call("software.ps.uninstall"));
      break;
    case "ps-focus":
      print("software.ps.focus", await call("software.ps.focus", rest[0] ? { pid: Number(rest[0]) } : {}));
      break;
    case "krita-install":
      print("software.krita.install", await call("software.krita.install"));
      break;
    case "krita-uninstall":
      print("software.krita.uninstall", await call("software.krita.uninstall"));
      break;
    case "auto": {
      const opts = rest[0] ? JSON.parse(rest[0]) : {};
      const begin = await call("picker.begin", {}, 20000);
      if (begin.error) {
        print("picker.begin", begin);
        break;
      }
      const res = await call(
        "picker.commit",
        {
          x: opts.x ?? 60,
          y: opts.y ?? 60,
          format: "hex",
          saveHistory: opts.saveHistory ?? false,
          foregroundPid: opts.foregroundPid ?? null,
          autoApply: opts.autoApply ?? true,
        },
        20000,
      );
      print("picker.commit (autoApply)", res);
      if (res.result?.autoApply) console.log("AUTO_APPLY_STATUS=" + res.result.autoApply.status);
      break;
    }
    case "csp-pair":
      print("software.csp.pairUrl", await call("software.csp.pairUrl", { url: rest[0] || "" }));
      break;
    case "csp-unpair":
      print("software.csp.unpair", await call("software.csp.unpair"));
      break;
    case "sai2-record":
      print("software.sai2.record", await call("software.sai2.record", rest[0] ? JSON.parse(rest[0]) : {}));
      break;
    default:
      console.error("unknown command", cmd);
      code = 2;
  }
} catch (e) {
  console.error("driver error:", e);
  code = 1;
}
try {
  proc.stdin.write(JSON.stringify({ id: 9999, method: "lifecycle.deactivate", params: {} }) + "\n");
} catch {}
await new Promise((r) => setTimeout(r, 150));
proc.kill();
if (stderr && process.env.LINK_LIVE_VERBOSE) console.error(stderr);
process.exit(code);