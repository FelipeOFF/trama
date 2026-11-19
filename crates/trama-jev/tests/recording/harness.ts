// Recording harness for the Rust port (trama-jev). Not part of the original library: it wraps the
// JS-shaped exports (`compact` with a `JevAsker`, `JevClient` and `compactMessages` with `fetch`)
// in data-only functions, so rust-anything can record them case by case. Every Jev here is fake:
// no request leaves the process.
import { compact, compactMessages, JevClient } from '../src/index.js';
import type { CompactOptions, JevAsker, JevQuestions, JevResponse, Message } from '../src/index.js';

/** A scripted Jev. */
export interface FakeJev {
  /** `noul` answered to every `call_*` question (default 1). */
  call?: number;
  /** `noul` answered to every `result_*` question (default 1). */
  result?: number;
  /** Answer objects by question name, any shape, replacing the scripted ones. */
  answers?: Record<string, unknown>;
  /** Request number (1-based) whose answers leave out every question; 0 for none. */
  dropAnswersOf?: number;
  /** Message every request (or only `failRequest`) rejects with. */
  fail?: string;
  /** Only this request (1-based) fails; 0 or absent for all. */
  failRequest?: number;
}

/** A scripted HTTP reply of the System One. */
export interface FakeReply {
  status?: number;
  /** Raw body; when absent, the answers of `jev` are sent as JSON. */
  body?: string;
  /** The transport itself fails with this message. */
  throws?: string;
}

function answersFor(jev: FakeJev, questions: JevQuestions, request: number): Record<string, unknown> {
  const answers: Record<string, unknown> = {};
  if (jev.dropAnswersOf === request) return answers;
  for (const name of Object.keys(questions)) {
    const scripted = name.startsWith('call_') ? (jev.call ?? 1) : (jev.result ?? 1);
    answers[name] =
      jev.answers && name in jev.answers ? jev.answers[name] : { type: 'noul', noul: scripted };
  }
  return answers;
}

function fails(jev: FakeJev, request: number): boolean {
  return jev.fail !== undefined && (!jev.failRequest || jev.failRequest === request);
}

/**
 * `compact` with a scripted Jev; returns the result (without `ms`) and every request made. The
 * state is kept whole for the first request; the later ones say whether they resent it unchanged.
 */
export async function compactScripted(
  messages: Message[],
  options: CompactOptions,
  jev: FakeJev,
): Promise<unknown> {
  const requests: { questions: JevQuestions; state?: unknown; sameState?: boolean }[] = [];
  let first = '';
  const asker: JevAsker = {
    async ask(state, questions): Promise<JevResponse> {
      if (requests.length === 0) {
        first = JSON.stringify(state);
        requests.push({ questions, state });
      } else {
        requests.push({ questions, sameState: JSON.stringify(state) === first });
      }
      const request = requests.length;
      if (fails(jev, request)) throw new Error(jev.fail);
      return { answers: answersFor(jev, questions, request) as JevResponse['answers'] };
    },
  };
  const result = await compact(messages, asker, options);
  const { ms: _ms, ...stats } = result.stats;
  return { messages: result.messages, decisions: result.decisions, stats, requests };
}

type Seen = { url: string; method: string; headers: unknown; body: string };

function fakeFetch(seen: Seen[], reply: FakeReply, jev: FakeJev): typeof fetch {
  return (async (url: string | URL | Request, init?: RequestInit) => {
    const body = String(init?.body);
    seen.push({ url: String(url), method: String(init?.method), headers: init?.headers, body });
    if (reply.throws !== undefined) throw new Error(reply.throws);
    const text =
      reply.body ??
      JSON.stringify({ answers: answersFor(jev, JSON.parse(body).questions ?? {}, seen.length) });
    return new Response(text, { status: reply.status ?? 200 });
  }) as typeof fetch;
}

/** One `JevClient.ask` over a fake `fetch`; returns the requests sent and the parsed response. */
export async function clientAsk(
  options: { apiKey?: string; model?: string; baseUrl?: string },
  state: unknown,
  questions: JevQuestions,
  reply: FakeReply,
): Promise<unknown> {
  const seen: Seen[] = [];
  const client = new JevClient({
    ...options,
    apiKey: options.apiKey ?? '',
    fetch: fakeFetch(seen, reply, {}),
  });
  const response = await client.ask(state as object, questions);
  return { requests: seen, response };
}

/** `compactMessages` over a fake `fetch`; returns the result (without `ms`) and the requests. */
export async function compactMessagesScripted(
  messages: Message[],
  options: CompactOptions & { apiKey?: string; model?: string; baseUrl?: string },
  reply: FakeReply,
  jev: FakeJev,
): Promise<unknown> {
  const seen: Seen[] = [];
  const result = await compactMessages(messages, {
    ...options,
    apiKey: options.apiKey ?? '',
    fetch: fakeFetch(seen, reply, jev),
  });
  const { ms: _ms, ...stats } = result.stats;
  return { messages: result.messages, decisions: result.decisions, stats, requests: seen };
}
