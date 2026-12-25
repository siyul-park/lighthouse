// lang-typescript is the Lighthouse language plugin for TypeScript and JavaScript.
// It speaks the plugin protocol on stdin and stdout.
import { isMainThread, Worker } from "node:worker_threads";

const ID = "lang-typescript";
const VERSION = "0.1.0";
const MIN_NODE = 24;
/** The stack of the thread that analyzes: the compiler recurses once or more for each level of a syntax tree. */
const STACK_MB = 64;

const major = Number(process.versions.node.split(".")[0]);
if (major < MIN_NODE) {
  process.stderr.write(`${ID}: Node ${MIN_NODE} or newer is required, found ${process.versions.node}\n`);
  process.exit(1);
}

if (isMainThread) {
  // Only a thread of its own can be given a stack the runtime may safely use all of.
  const worker = new Worker(new URL(import.meta.url), { resourceLimits: { stackSizeMb: STACK_MB }, stdin: true });
  process.stdin.pipe(worker.stdin!);
  worker.on("exit", (code) => {
    process.exitCode = code;
    process.stdin.destroy();
  });
} else {
  // Only the thread that analyzes loads the compiler.
  const [{ Provider }, { serve }] = await Promise.all([import("./provider.ts"), import("./sdk/server.ts")]);
  const code = await serve(process.stdin, process.stdout, new Provider(ID, VERSION));
  if (code !== 0) process.stderr.write(`${ID}: input ended before shutdown and exit\n`);
  process.exit(code);
}
