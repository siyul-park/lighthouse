import type { Readable, Writable } from "node:stream";
import { StreamMessageReader, StreamMessageWriter } from "vscode-jsonrpc/node";
import type {
  Holder,
  IndexParams,
  IndexResult,
  InitializeParams,
  InitializeResult,
  LanguageManifest,
  Node,
  Reference,
} from "./wire.ts";
import { PROTOCOL_VERSION } from "./wire.ts";

/** Adds a reference held by `from`: to the last group when that is the holder's, to a new group otherwise. */
export function hold(groups: Holder[], from: Node, reference: Reference): void {
  const last = groups[groups.length - 1];
  const same = last !== undefined && JSON.stringify(last.from) === JSON.stringify(from);
  if (same) last.references.push(reference);
  else groups.push({ from, references: [reference] });
}

const PARSE_ERROR = -32700;

const METHOD_NOT_FOUND = -32601;
const INVALID_PARAMS = -32602;
const INTERNAL_ERROR = -32603;
const REQUEST_FAILED = -32803;
const NOT_INITIALIZED = -32002;
/** What a language provider is: its identity, the languages it declares and how it indexes. */
export interface Provider {
  /** The plugin id. */
  readonly name: string;
  readonly version: string;
  manifest(): LanguageManifest[];
  index(params: IndexParams): IndexResult;
}

interface Incoming {
  id?: number | string | null;
  method?: string;
  params?: unknown;
}

interface Failure {
  code: number;
  message: string;
}

/** What the loop knows of the conversation. */
interface Session {
  initialized: boolean;
  shutdown: boolean;
}

type Outcome = { result: unknown } | Failure;

/** The requests of one conversation, answered in the order they arrive. */
class Loop {
  private queue: Promise<void> = Promise.resolve();
  private done = false;
  private readonly session: Session = { initialized: false, shutdown: false };

  constructor(
    private readonly provider: Provider,
    private readonly writer: StreamMessageWriter,
    private readonly resolve: (code: number) => void,
  ) {}

  attach(reader: StreamMessageReader): void {
    reader.onError((error) =>
      this.enqueue(async () => {
        await reply(this.writer, null, { code: PARSE_ERROR, message: error.message });
        this.finish(1);
      }),
    );
    // The reader hands a message over only after one turn of the event loop, which it asked for when the message
    // arrived, but reports the close at once: one more turn puts the close behind every message.
    reader.onClose(() => setImmediate(() => this.enqueue(() => this.finish(this.exitCode()))));
    reader.listen((message) => this.enqueue(() => this.handle(message as Incoming)));
  }

  private enqueue(task: () => void | Promise<void>): void {
    this.queue = this.queue.then(task);
  }

  private exitCode(): number {
    return this.session.shutdown ? 0 : 1;
  }

  private finish(code: number): void {
    if (this.done) return;
    this.done = true;
    this.resolve(code);
  }

  private async handle(incoming: Incoming): Promise<void> {
    if (this.done) return;
    if (incoming.method === "exit") {
      this.finish(this.exitCode());
      return;
    }
    if (incoming.method === undefined) return;
    const outcome = dispatch(this.provider, incoming, this.session);
    if (incoming.id === undefined || incoming.id === null) return;
    await reply(this.writer, incoming.id, outcome);
  }
}

/**
 * Serves requests from `input` on `output` until the host sends `exit` or
 * closes the input, and returns the exit code: 0 after `shutdown` and `exit`
 * (or an input that closes after `shutdown`), 1 otherwise.
 */
export function serve(input: Readable, output: Writable, provider: Provider): Promise<number> {
  return new Promise((resolve) => {
    new Loop(provider, new StreamMessageWriter(output), resolve).attach(new StreamMessageReader(input));
  });
}

async function reply(writer: StreamMessageWriter, id: number | string | null, outcome: Outcome): Promise<void> {
  const body =
    "result" in outcome
      ? { jsonrpc: "2.0", id, result: outcome.result }
      : { jsonrpc: "2.0", id, error: { code: outcome.code, message: outcome.message } };
  await writer.write(body as never);
}

function dispatch(provider: Provider, message: Incoming, session: Session): Outcome {
  try {
    return route(provider, message, session);
  } catch (error) {
    const reason = error instanceof Error ? error.message : String(error);
    return { code: INTERNAL_ERROR, message: `panic: ${reason}` };
  }
}

function route(provider: Provider, message: Incoming, session: Session): Outcome {
  switch (message.method) {
    case "initialize": {
      const params = decode<InitializeParams>(message.params, ["protocolVersion", "clientInfo", "workspaceFolders"]);
      if ("code" in params) return params;
      if (params.protocolVersion !== PROTOCOL_VERSION) {
        return {
          code: REQUEST_FAILED,
          message: `host speaks protocol ${params.protocolVersion}, this plugin speaks ${PROTOCOL_VERSION}`,
        };
      }
      session.initialized = true;
      return { result: initialize(provider) };
    }
    default:
      break;
  }
  if (!session.initialized) {
    return { code: NOT_INITIALIZED, message: `\`${message.method}\` before \`initialize\`` };
  }
  switch (message.method) {
    case "lighthouse/index": {
      const params = decode<IndexParams>(message.params, ["project", "units"]);
      if ("code" in params) return params;
      return { result: provider.index(params) };
    }
    case "shutdown":
      session.shutdown = true;
      return { result: null };
    default:
      return { code: METHOD_NOT_FOUND, message: `unknown method ${message.method}` };
  }
}

/** The answer to the handshake. */
function initialize(provider: Provider): InitializeResult {
  return {
    protocolVersion: PROTOCOL_VERSION,
    serverInfo: { name: provider.name, version: provider.version },
    capabilities: { languages: provider.manifest() },
  };
}

/** Refuses params that lack a required member, as the Rust server does for the fields its types require. */
function decode<T>(params: unknown, required: readonly string[]): T | Failure {
  if (typeof params !== "object" || params === null || Array.isArray(params)) {
    return { code: INVALID_PARAMS, message: "params must be an object" };
  }
  for (const name of required) {
    if (!(name in params)) return { code: INVALID_PARAMS, message: `missing field \`${name}\`` };
  }
  return params as T;
}
