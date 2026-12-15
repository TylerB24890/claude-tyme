import type { EngineInterface, On } from 'claude-code'
import { eventsFifo, oneLine, send } from './send'

type Call = { id: string; agent: string; tool: string; preview: string }

const EDITS = new Set(['Edit', 'Write', 'MultiEdit'])

/** Calls whose check came back `ask`, newest last; the permission prompt that opens next is for one of them. */
const asking: Call[] = []

let cwd = ''

/** Marks the session folder so the shell plugin, if still installed, stays quiet, then reports the start. */
export async function sessionStarted($: EngineInterface, events: string | undefined, folder: string) {
  cwd = folder
  if (events === undefined) {
    return
  }

  await $.fs.write(markerOf(events), '')
  await sendAll($, events, [`session-start;${oneLine(cwd)}`, 'reset'])
}

export const signals = (on: On) => {
  on('session.end', async ($, e, next) => {
    const events = await eventsFifo($)
    if (events !== undefined && (e.reason === 'clear' || e.reason === 'resume')) {
      await sendAll($, events, [`session-start;${oneLine(cwd)}`, 'reset'])
    } else if (events !== undefined) {
      await $.fs.remove(markerOf(events)).catch(() => undefined)
    }

    return next(e)
  })

  on('prompt.submit', async ($, e, next) => {
    await sendIfTyme($, ['prompt-submit'])

    return next(e)
  })

  on('tool.call', async ($, e, next) => {
    const call = callOf(e.tool_use_id, e.agentId, e.tool, e)
    const path = (e as Record<string, unknown>).file_path
    const events = await eventsFifo($)
    if (events !== undefined) {
      if (e.tool === 'AskUserQuestion') {
        await send($, events, 'ask')
      }
      if (EDITS.has(e.tool) && typeof path === 'string') {
        await baseline($, events, path)
      }
      await send($, events, toolLine('tool-start', call))
    }

    const result = await next(e)

    forget(call.id)
    await sendIfTyme($, [`tool-done;${call.agent};${call.id}`])

    return result
  })

  on('tool.check', async ($, e, next) => {
    const verdict = await next(e)

    if (verdict.decision === 'ask' && e.tool !== 'AskUserQuestion') {
      asking.push(callOf(e.tool_use_id, e.agentId, e.tool, e.input))
    }

    return verdict
  })

  on('tool.judge', async ($, e, next) => {
    const verdict = await next(e)

    if (verdict.decision === 'deny') {
      await sendIfTyme($, [toolLine('denied', callOf(e.tool_use_id, e.agentId, e.tool, e.input))])
    }

    return verdict
  })

  on('session.state', async ($, e, next) => {
    if (e.status === 'waiting' && e.waitingFor === 'permission prompt') {
      const call = asking.at(-1)
      const detail = call === undefined ? '' : oneLine(`${call.tool}${call.preview ? `: ${call.preview}` : ''}`).slice(0, 80)
      await sendIfTyme($, [detail ? `permission;${detail}` : 'permission', ...(call ? [toolLine('asked', call)] : [])])
    } else if (e.status === 'idle') {
      await sendIfTyme($, ['idle'])
    }

    return next(e)
  })

  on('turn.complete', async ($, e, next) => {
    const answer = await next(e)

    if (e.agentId === undefined && e.reason !== 'aborted') {
      await sendIfTyme($, [await stopLine($, e.reason)])
    }

    return answer
  })

  on('agent.spawn', async ($, e, next) => {
    const spawned = await next(e)

    if (spawned.agentId !== undefined) {
      await sendIfTyme($, [`agent-start;${spawned.agentId};${oneLine(e.subagentType)}`])
    }

    return spawned
  })

  on('agent.report', async ($, e, next) => {
    await sendIfTyme($, [`agent-stop;${e.agentId}`])

    return next(e)
  })
}

function markerOf(events: string) {
  return events.replace(/claude-events$/, 'mod-loaded')
}

async function sendAll($: EngineInterface, events: string, lines: string[]) {
  for (const line of lines) {
    await send($, events, line)
  }
}

async function sendIfTyme($: EngineInterface, lines: string[]) {
  const events = await eventsFifo($)
  if (events !== undefined) {
    await sendAll($, events, lines)
  }
}

function callOf(id: string | undefined, agent: string | undefined, tool: string, input: unknown): Call {
  return { id: id ?? '', agent: agent ?? '', tool, preview: previewOf(input) }
}

/** The same field signal.sh shows: the command, else the file, the URL or the search pattern. */
function previewOf(input: unknown) {
  const fields = (input ?? {}) as Record<string, unknown>
  const found = [fields.command, fields.file_path, fields.url, fields.pattern].find(value => typeof value === 'string')

  return oneLine(String(found ?? '')).slice(0, 80)
}

function toolLine(name: string, call: Call) {
  return `${name};${call.id};${call.agent};${call.tool};${call.preview}`
}

function forget(id: string) {
  const index = asking.findIndex(call => call.id === id)
  if (index !== -1) {
    asking.splice(index, 1)
  }
}

/** A turn that ends while background agents still run is paused: they wake Claude again when done. */
async function stopLine($: EngineInterface, reason: string) {
  if (reason === 'error' || reason === 'refusal') {
    return reason === 'refusal' ? 'stop-failure;refusal' : 'stop-failure'
  }

  const agents = await $.agent.list()
  return agents.some(agent => agent.status === 'running') ? 'paused' : 'stop'
}

/** Keeps a copy of a file outside git before Claude first edits it, so the changes panel can diff it; a new file is marked as created. */
async function baseline($: EngineInterface, events: string, path: string) {
  if (!path.startsWith('/') || path.split('/').includes('..')) {
    return
  }

  let folder = path.slice(0, path.lastIndexOf('/')) || '/'
  while (!(await $.fs.exists(folder))) {
    folder = folder.slice(0, folder.lastIndexOf('/')) || '/'
  }
  const git = await $.process.run(['git', '-C', folder, 'rev-parse', '--is-inside-work-tree'])
  if (git.exitCode === 0) {
    return
  }

  const dir = events.replace(/\/claude-events$/, '')
  const copy = `${dir}/baseline${path}`
  if (await $.fs.exists(copy)) {
    return
  }
  const stat = await $.fs.stat(path).catch(() => undefined)
  if (stat?.kind === 'file') {
    await $.fs.copy(path, copy)
  } else {
    await $.fs.write(copy, '')
    await $.fs.write(`${dir}/created${path}`, '')
  }
}
