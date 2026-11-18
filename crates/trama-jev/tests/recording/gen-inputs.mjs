// Generates the hand-made and seeded-random inputs that rust-anything records against the
// original fast-jev-compaction. Usage: node --import=<tsx loader> gen-inputs.mjs <repo> <out-dir>
// The original is imported only to compute call ids and token sizes for the inputs.
import { writeFileSync } from 'node:fs'
import { pathToFileURL } from 'node:url'
import { join } from 'node:path'

const [repo, out] = process.argv.slice(2)
const lib = await import(pathToFileURL(join(repo, 'src/index.ts')).href)
const { collectToolCalls, fitState, resolveOptions, estimateTokens } = lib

// mulberry32: a small seeded PRNG, so every run generates the same inputs.
let seed = 0x5eed1234
const rand = () => {
  seed |= 0; seed = (seed + 0x6d2b79f5) | 0
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed)
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296
}
const int = (n) => Math.floor(rand() * n)
const pick = (xs) => xs[int(xs.length)]
const chance = (p) => rand() < p

const WORDS = ['the', 'fix', 'test', 'failing', 'src/a.ts', 'função', 'naïve', 'café', 'über', '日本語',
  'テスト', '😀', '👍🏽', '🧪', 'λ', 'ΣΑΣ', 'straße', 'İstanbul', 'K', 'ﬁle', '42', '3.14', '0x1F',
  'x=1;', '"quoted"', "it's", 'back\\slash', 'tab\there', 'a b', 'nbsp ', ' ', '﻿bom',
  'é', '‍', '\u0007bell', 'CRLF\r\n', '{json:true}', '[1,2]', '<tag>', 'a_b-c', 'ok', 'error:',
  'expected', 'received', 'TypeError', 'ENOENT', 'npm', 'cargo', '1e21', '-0', 'NaN']
const sentence = (n) => Array.from({ length: n }, () => pick(WORDS)).join(chance(0.2) ? '\n' : ' ')
const blob = (n) => {
  let s = ''
  while (s.length < n) s += `${sentence(8 + int(12))}\n`
  // Cut by code points: a split surrogate pair is not valid JSON for the recorder.
  return Array.from(s).slice(0, n).join('')
}

const FILES = ['src/a.ts', 'src/b.ts', 'src/lib/über.rs', 'docs/日本語.md', 'tests/a 😀.test.ts', 'Cargo.toml']
function toolInput(tool) {
  switch (tool) {
    case 'Read': return chance(0.3) ? { file_path: pick(FILES), offset: int(400), limit: 200 } : { file_path: pick(FILES) }
    case 'Bash': return chance(0.5) ? { command: pick(['npm test', 'cargo test --workspace', 'ls -la\nwc -l *', 'grep -rn "x" .']), timeout: 120000 } : { command: 'git status', description: 'Show status' }
    case 'Edit': return { file_path: pick(FILES), old_string: sentence(6), new_string: sentence(9), replace_all: chance(0.2) }
    case 'Write': return { file_path: pick(FILES), content: blob(200 + int(900)) }
    case 'Grep': return { pattern: pick(['fn \\w+', 'TODO', '"[^"]*"']), path: 'src', glob: '*.ts', '-n': true, head_limit: 50 }
    case 'Odd': return { 10: 'ten', 2: 'two', b: [1, 2.5, null, true, { nested: { deep: 'é' } }], a: 1e21, f: 0.1, n: -7, s: '  spaced \t out  ' }
    case 'Empty': return {}
    default: return { query: sentence(3) }
  }
}
const TOOLS = ['Read', 'Read', 'Bash', 'Edit', 'Write', 'Grep', 'Odd', 'Empty', 'WebFetch']

let ids = 0
/** A realistic transcript: a prompt, rounds of (assistant calls, user results), follow-ups. */
function transcript({ rounds = 6, bigResults = false, attach = 0.5, unicode = true } = {}) {
  const messages = [{ role: 'user', text: sentence(10 + int(20)), toolUses: [] }]
  for (let r = 0; r < rounds; r += 1) {
    const uses = []
    const results = []
    const n = 1 + int(chance(0.25) ? 3 : 1)
    for (let k = 0; k < n; k += 1) {
      const tool = pick(TOOLS)
      const id = `toolu_${(ids += 1).toString(36)}`
      const size = bigResults ? 400 + int(1800) : int(400)
      const text = unicode ? blob(size) : 'x'.repeat(size)
      const isError = chance(0.15)
      const use = { tool_use_id: id, tool, input: toolInput(tool) }
      if (chance(attach)) { use.text = text; if (isError || chance(0.3)) use.isError = isError }
      uses.push(use)
      if (!chance(0.07)) results.push(chance(0.5) ? { tool_use_id: id, text, isError } : { tool_use_id: id, text })
    }
    messages.push({ role: 'assistant', text: chance(0.4) ? sentence(5 + int(30)) : (chance(0.1) ? '  \n ' : ''), toolUses: uses })
    messages.push({ role: 'user', text: chance(0.1) ? sentence(4) : '', toolUses: [], toolResults: results })
    if (chance(0.2)) messages.push({ role: 'user', text: chance(0.5) ? sentence(6) : blob(600 + int(300)), toolUses: [] })
    if (chance(0.1)) messages.push({ role: 'assistant', text: blob(600 + int(300)), toolUses: [] })
  }
  messages.push({ role: 'assistant', text: sentence(6), toolUses: [] })
  return messages
}

// The fixtures of the original test suite, rebuilt as data.
const msg = (role, text, extra = {}) => ({ role, text, toolUses: [], ...extra })
const callMsg = (id, tool, input, text) => msg('assistant', '', { toolUses: [{ tool_use_id: id, tool, input, text }] })
const resultMsg = (id, text, isError = false) => msg('user', '', { toolResults: [{ tool_use_id: id, text, isError }] })
const fileA = 'export const a = 1;\n'.repeat(50)
const fileB = 'export const b = 2;\n'.repeat(50)
const suite = () => [
  msg('user', 'Never edit anything under src/generated. Fix the failing test.'),
  callMsg('tool-1', 'Read', { file_path: 'src/a.ts' }, fileA),
  resultMsg('tool-1', fileA),
  msg('assistant', 'a.ts looks fine; checking b.ts'),
  callMsg('tool-2', 'Read', { file_path: 'src/b.ts' }, fileB),
  resultMsg('tool-2', fileB),
  callMsg('tool-3', 'Bash', { command: 'npm test' }, 'FAIL b.test.ts'),
  resultMsg('tool-3', 'FAIL b.test.ts: expected 2 to be 3', true),
  msg('assistant', 'The failure is in b.test.ts; fixing now.'),
  msg('user', 'go ahead'),
]
const forty = () => {
  const messages = [msg('user', 'start')]
  for (let i = 0; i < 40; i += 1) messages.push(callMsg(`c${i}`, 'Read', { file_path: `/repo/src/module-${i}.ts` }, 'x'), resultMsg(`c${i}`, 'x'))
  messages.push(msg('assistant', 'done'))
  return messages
}
const longTexts = () => {
  const long = (n) => `${n} ` + 'lorem ipsum '.repeat(300)
  return [msg('user', long(0)), msg('assistant', long(1)), msg('user', long(2)), msg('assistant', long(3)), msg('user', 'latest')]
}
const writeBig = () => [msg('user', 'start'), callMsg('w', 'Write', { file_path: 'x.ts', content: 'x'.repeat(5000) }, 'ok'), resultMsg('w', 'ok'), msg('assistant', 'written')]

const files = { state: [], compact: [], request: [], harness: [] }
const add = (file, fn, ...args) => files[file].push({ fn, args: args.map((a) => (a === undefined ? { $undefined: true } : a)) })
// JSON has no NaN/Infinity/-0: rust-anything reads them as markers.
const NaNm = { $num: 'NaN' }, Inf = { $num: 'Infinity' }, NInf = { $num: '-Infinity' }, NZero = { $num: '-0' }

// ---- state.ts -------------------------------------------------------------------------------
const strings = ['', ' ', 'hello world', 'internationalization', '12345678', '123', 'a1b2c3', '😀', 'a😀b', '﻿',
  '        　\u0085᠎', 'ﬁ ǅ Ⅷ ① ٣ ۳ ߃', 'KELVIN K ſ',
  JSON.stringify({ file_path: '/Users/x/src/a.ts', old_string: 'a = 1;', n: 42 }), 'x'.repeat(1000), sentence(40), blob(3000),
  '\\n\\t\\"', '\t\n\v\f\r', 'abcdefghijklmnopqrstuvwxyz', 'a'.repeat(6), 'a'.repeat(7), 'a'.repeat(13), '0.9 0.9 0.9 0.9 0.9 0.9 0.9 0.9 0.9 0.9 ...........']
for (const s of strings) add('state', 'estimateTokens', s)
for (let i = 0; i < 40; i += 1) add('state', 'estimateTokens', JSON.stringify(transcript({ rounds: 1 + int(3) }).slice(0, 3)))
for (const s of ['', 'abc', 'abcdef', '😀😀😀', 'a😀b', '日本語のテキスト', 'x'.repeat(600), '﻿bom'])
  for (const n of [0, 1, 2, 3, 4, 5, 6, 0.5, 2.5, -1, 1000, 500, NaNm, Inf, NInf, NZero]) add('state', 'truncate', s, n)
for (const args of [[0, 10, 6], [3, 10, 6], [4, 10, 6], [9, 10, 6], [5, 10, 0], [9, 10, 0], [10, 10, 0], [1, 1, 1], [0.5, 2, 1], [2, 1, 6], [NZero, 1, 0]]) add('state', 'isPinned', ...args)

const corpus = [suite(), forty(), longTexts(), writeBig()]
for (let i = 0; i < 18; i += 1) corpus.push(transcript({ rounds: 1 + int(6), bigResults: chance(0.3), attach: rand(), unicode: chance(0.8) }))
// Edge transcripts: results before calls, duplicate ids, results in the first message, empty.
corpus.push([])
corpus.push([msg('user', 'only')])
corpus.push([msg('user', '', { toolResults: [{ tool_use_id: 'a', text: 'early' }] }), callMsg('a', 'Read', {}, 'late'), resultMsg('a', 'again')])
corpus.push([msg('user', 'go'), msg('assistant', '', { toolUses: [{ tool_use_id: 'd', tool: 'Read', input: { p: 1 } }, { tool_use_id: 'd', tool: 'Bash', input: { c: 2 } }] }), resultMsg('d', 'dup'), msg('user', 'next')])
corpus.push([callMsg('first', 'Read', { f: 1 }, 'r'), resultMsg('first', 'r'.repeat(900)), msg('user', '   '), msg('assistant', '\t'), msg('user', 'end')])

for (const messages of corpus) {
  for (const p of messages === corpus[0] ? [0, 1, 3, 6, 100, 2.5, -1, NaNm] : [0, 1, 6]) add('state', 'collectToolCalls', messages, p)
  add('state', 'goalFromMessages', messages)
}

for (const messages of corpus) {
  for (const preserve of [0, 1, 6]) {
    const calls = collectToolCalls(messages, preserve)
    let full = 1000
    try { full = fitState(messages, calls, { maxStateTokens: 1e9, preserveRecentMessages: preserve, goal: '' }).tokens } catch {}
    const fractions = preserve === 1 ? [1, 0.75, 0.5, 0.3, 0.18, 0.1] : [0.6, 0.25]
    const limits = new Set(fractions.map((f) => Math.floor(full * f)))
    if (messages === corpus[0]) for (const extra of [1e9, full - 1, 50, 2.5, NaNm, Inf]) limits.add(extra)
    for (const maxStateTokens of limits) {
      const goal = pick(['', '', 'fix the test', 'ünïcödé goal 😀'])
      add('state', 'fitState', messages, calls, { maxStateTokens, preserveRecentMessages: preserve, goal })
    }
  }
}
// Calls that do not match their messages, inputs of other shapes.
const s = suite()
const odd = collectToolCalls(s, 0).map((c, k) => ({ ...c, callIndex: [1, 0.5, NaNm, 4, NZero, 99][k % 6], resultChars: [1e21, 0.25, -3, 7][k % 4], input: [{ a: 'b c\n d' }, [1, 'two', { x: 3 }], 'str😀ing', 5, true, { k: null }][k % 6] }))
for (const maxStateTokens of [1e9, 400, 330, 300, 250, 200, 150]) add('state', 'fitState', s, odd, { maxStateTokens, preserveRecentMessages: 1, goal: 'g' })
// Inputs that are not objects, down to the one-line stage: Object.entries of each shape.
const shapes = [[1, 'two', { x: 3 }], 'strïng ok', 5, true, { k: null }, { a: 'b c\n d', n: 1.5, '1': 'one' }]
for (const part of [shapes.slice(0, 3), shapes.slice(3)]) {
  const shaped = collectToolCalls(s, 0).map((c, k) => ({ ...c, input: part[k] }))
  for (const maxStateTokens of [1e9, 400, 330, 300, 270, 250, 220, 200]) add('state', 'fitState', s, shaped, { maxStateTokens, preserveRecentMessages: 1, goal: 'g' })
}
add('state', 'fitState', s, [{ ...collectToolCalls(s, 0)[0], input: null }], { maxStateTokens: 1e9, preserveRecentMessages: 0, goal: '' })
add('state', 'fitState', s, [{ ...collectToolCalls(s, 0)[0], input: null }], { maxStateTokens: 120, preserveRecentMessages: 0, goal: '' })
add('state', 'fitState', [msg('user', 'a'.repeat(2000)), msg('assistant', 'b')], [], { maxStateTokens: 50, preserveRecentMessages: 0, goal: 'fix the test' })

// ---- compact.ts -----------------------------------------------------------------------------
for (const options of [undefined, {}, { keepThreshold: 0.7 }, { keepThreshold: NaNm, preserveRecentMessages: 2.7, truncateHeadChars: -1.2 },
  { preserveRecentMessages: -3, maxStateTokens: 0, maxRequestTokens: -5 }, { maxStateTokens: 2.5, maxRequestTokens: 1e21, goal: 'g' },
  { goal: '', keepThreshold: Inf, preserveRecentMessages: NInf }, { truncateHeadChars: 0.9, preserveRecentMessages: NZero },
  { keepThreshold: '0.7', preserveRecentMessages: '3', maxStateTokens: null, goal: null }, { keepThreshold: -0.5, truncateHeadChars: 1e300 }])
  add('compact', 'resolveOptions', options)
const someCalls = corpus.flatMap((m) => collectToolCalls(m, 1)).slice(0, 120)
for (const c of someCalls.slice(0, 60)) add('compact', 'questionsFor', c)
add('compact', 'questionsFor', { ...someCalls[0], resultChars: 1e21, id: 't99', tool: 'Wéird "tool"\n' })
for (const m of corpus) {
  const candidates = collectToolCalls(m, 1).filter((c) => !c.pinned)
  if (candidates.length === 0) continue
  for (const stateTokens of [0, 1000, 25000, 29000, 29600, 29800, 29900, 29950, 29990, 30000, 2.5, NaNm])
    add('compact', 'batchCalls', candidates, stateTokens, { maxRequestTokens: 30000 })
  add('compact', 'batchCalls', candidates, 100, { maxRequestTokens: 400 })
  add('compact', 'batchCalls', candidates, 100, { maxRequestTokens: 250.5 })
}
const answersGrid = [0, 0.1, 0.4999999999, 0.5, 0.5000001, 0.7, 0.9, 1, NaNm, -0.2, 1.5, Inf]
for (const keepCall of answersGrid)
  for (const keepResult of answersGrid)
    add('compact', 'decideCall', { id: 't1', tool: 'Read', pinned: false }, { keepCall, keepResult }, { keepThreshold: 0.5 })
for (const keepThreshold of [0, 0.3, 1, NaNm, Inf, NInf])
  add('compact', 'decideCall', { id: 't2', tool: 'Bash', pinned: false }, { keepCall: 0.6, keepResult: 0.3 }, { keepThreshold })
add('compact', 'decideCall', { id: 't3', tool: 'Edit', pinned: true }, { keepCall: 0, keepResult: 0 }, { keepThreshold: 0.5 })
const actions = ['keep', 'drop_result', 'drop_call']
for (const m of corpus) {
  const calls = collectToolCalls(m, 1)
  if (calls.length === 0) continue
  for (const head of m === corpus[0] ? [300, 0, 50, 1000, 2.5, -10] : [300, 0, 50]) {
    const decisions = calls.map((c) => ({ id: c.id, tool: c.tool, keepCall: 0, keepResult: 0, action: c.pinned ? 'keep' : pick(actions), reason: 'kept' }))
    add('compact', 'applyDecisions', m, decisions, calls, head)
  }
  add('compact', 'applyDecisions', m, calls.map((c) => ({ id: c.id, tool: c.tool, keepCall: 0, keepResult: 0, action: 'drop_call', reason: 'call_dropped' })), calls, 300)
  add('compact', 'applyDecisions', m, calls.map((c) => ({ id: c.id, tool: c.tool, keepCall: 0, keepResult: 0, action: 'drop_result', reason: 'result_dropped' })), calls, 300)
}
for (const m of corpus) for (const message of m.slice(0, 6)) add('compact', 'messageChars', message)
for (const stats of [{ charsBefore: 0, charsAfter: 0 }, { charsBefore: 1000, charsAfter: 250 }, { charsBefore: 3, charsAfter: 3 }, { charsBefore: 7, charsAfter: 9 }, { charsBefore: NZero, charsAfter: 5 }])
  add('compact', 'reductionRatio', { stats })

// ---- request.ts -----------------------------------------------------------------------------
const states = [{ a: 1 }, 'state text', fitState(suite(), collectToolCalls(suite(), 1), { maxStateTokens: 1e9, preserveRecentMessages: 1, goal: '' }).state,
  { n: [1e21, 1.5, 0.1, 123456789012, 5e-7, 1e-7, 2 ** 53 + 2, -0.000001] }, [], { '😀': 'ü \u0001\u001f"\\' }]
const questionSets = [{}, { q: { type: 'noul', instructions: 'x' } }, lib.questionsFor(collectToolCalls(suite(), 0)[0]),
  { c: { type: 'choice', instructions: 'pick', criteria: { a: 'A', b: null } }, s: { type: 'score', instructions: 'rate', criteria: ['low', 'high'] } }]
for (const params of [{ apiKey: 'k' }, { apiKey: 'secret-key', model: 'jev-test' }, { apiKey: 'k', baseUrl: 'http://127.0.0.1:9/v1/systemone' }, { apiKey: '', model: '', baseUrl: '' }, { apiKey: 'k', model: null, baseUrl: null }])
  for (const state of states) for (const questions of questionSets) add('request', 'buildJevRequest', params, state, questions)
const bodies = ['{"answers":{}}', '{}', 'not json', '', 'null', '[]', '{"answers":null}', '{"answers":[]}', '{"answers":"x"}', '{"answers":5}',
  '{"model":"jev-1","answers":{"q":{"type":"noul","noul":0.42}},"usage":{"input_tokens":10,"output_tokens":2}}',
  '{"answers":{"a":{"noul":1}},"answers":{"b":{"noul":0}}}', ' \n{"answers":{"x":{"noul":0.5}}}\t', '{"answers":{"é😀":{"noul":1e-7}}}',
  `{"answers":{},"pad":"${'p'.repeat(300)}"}`, '{"answers":{}} trailing', '{"answers":{"x":1.7976931348623157e308}}', 'boom', 'ab😀'.repeat(100)]
for (const text of bodies) for (const [status, ok] of [[200, true], [201, true], [500, false], [404, false], [200, false], [503, true]]) add('request', 'parseJevResponse', status, ok, text)
const answerMaps = [{}, { q: { noul: 0.4 } }, { q: { type: 'noul', noul: 0 } }, { q: { noul: '0.4' } }, { q: { noul: null } }, { q: null }, { q: 5 }, { q: [] }, { q: { noul: 1e308 } }, { q: { choice: 'a' } }, { q: { noul: true } }]
for (const answers of answerMaps) for (const name of ['q', 'missing', 'toString', '__proto__']) add('request', 'noulAnswer', answers, name)
add('request', 'noulAnswer', [{ noul: 0.3 }], '0')
add('request', 'noulAnswer', [{ noul: 0.3 }], '00')
add('request', 'noulAnswer', [{ noul: 0.3 }], 'length')

// ---- harness: compact(), JevClient, compactMessages ------------------------------------------
const scripts = [{}, { call: 0.9, result: 0.1 }, { call: 0.1, result: 0.1 }, { call: 0.5, result: 0.5 }, { call: 0.4999, result: 0.5001 },
  { fail: 'jev down' }, { fail: 'second fails', failRequest: 2 }, { dropAnswersOf: 1 }, { call: 0.95, result: 0.95 }]
function randomAnswers(messages, preserve) {
  const answers = {}
  for (const c of collectToolCalls(messages, preserve)) {
    answers[`call_${c.id}`] = { type: 'noul', noul: Math.round(rand() * 1000) / 1000 }
    answers[`result_${c.id}`] = { type: 'noul', noul: Math.round(rand() * 1000) / 1000 }
  }
  return answers
}
for (const messages of corpus) {
  for (const options of [{}, { preserveRecentMessages: 1 }, { preserveRecentMessages: 2, keepThreshold: 0.3, truncateHeadChars: 80 }]) {
    const preserve = resolveOptions(options).preserveRecentMessages
    add('harness', 'compactScripted', messages, options, pick(scripts))
    add('harness', 'compactScripted', messages, options, { answers: randomAnswers(messages, preserve) })
  }
  // Several requests: little room for questions once the state is in.
  let tokens = 0
  try { tokens = fitState(messages, collectToolCalls(messages, 1), { maxStateTokens: 25000, preserveRecentMessages: 1, goal: '' }).tokens } catch {}
  for (const extra of [150, 400]) add('harness', 'compactScripted', messages, { preserveRecentMessages: 1, maxRequestTokens: tokens + extra }, { answers: randomAnswers(messages, 1) })
  add('harness', 'compactScripted', messages, { preserveRecentMessages: 1, maxRequestTokens: tokens + 150 }, { fail: 'third fails', failRequest: 3 })
  add('harness', 'compactScripted', messages, { preserveRecentMessages: 1, maxRequestTokens: tokens + 10 }, {})
  add('harness', 'compactScripted', messages, { preserveRecentMessages: 1, maxStateTokens: 40 }, {})
}
add('harness', 'compactScripted', suite(), { preserveRecentMessages: 1 }, { answers: { call_t1: { noul: 0.5 } } })
add('harness', 'compactScripted', suite(), { preserveRecentMessages: 1 }, { answers: { call_t1: null, result_t2: { noul: 'x' } } })
add('harness', 'compactScripted', suite(), { preserveRecentMessages: 1, goal: 'explicit goal' }, { call: 0.2, result: 0.8 })
add('harness', 'compactScripted', [msg('user', 'hello'), msg('assistant', 'hi')], {}, {})

for (const options of [{ apiKey: 'k' }, { apiKey: 'k', model: 'jev-test', baseUrl: 'http://127.0.0.1:9/x' }, {}, { apiKey: '' }])
  for (const reply of [{}, { body: '{"answers":{"q":{"noul":0.4}}}' }, { status: 500, body: 'boom' }, { status: 404, body: '😀'.repeat(150) },
    { body: 'not json' }, { body: '{}' }, { throws: 'connection refused' }, { status: 204 }, { status: 302, body: 'moved' }, { status: 299, body: '{"answers":{}}' }])
    for (const [state, questions] of [['state', { q: { type: 'noul', instructions: 'x' } }], [states[2], lib.questionsFor(collectToolCalls(suite(), 0)[1])], [states[3], {}]])
      add('harness', 'clientAsk', options, state, questions, reply)

for (const messages of [suite(), forty(), corpus[6], corpus[9], corpus[12]]) {
  for (const options of [{ apiKey: 'k', preserveRecentMessages: 1 }, { apiKey: 'k2', model: 'jev-test', baseUrl: 'http://127.0.0.1:9/v1', keepThreshold: 0.6 }, { preserveRecentMessages: 1 }])
    for (const [reply, jev] of [[{}, { call: 0.9, result: 0.2 }], [{}, { answers: randomAnswers(messages, 1) }], [{ status: 429, body: 'slow down' }, {}], [{ body: '{"answers":{}}' }, {}], [{ throws: 'offline' }, {}]])
      add('harness', 'compactMessagesScripted', messages, options, reply, jev)
}

for (const [file, cases] of Object.entries(files)) {
  writeFileSync(join(out, `inputs-${file}.jsonl`), cases.map((c) => JSON.stringify(c)).join('\n') + '\n')
  console.log(file, cases.length)
}
