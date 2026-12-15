import type { EngineInterface, On } from 'claude-code'

const TOOL = 'show_in_editor'

const DESCRIPTION = `Opens a file in the editor pane beside the terminal and puts the cursor on a line, so the user sees the code itself.

Use it whenever you point the user at a specific place in the code: where a bug is, the function you are explaining, the line you changed, or where they should look next. Call it in addition to naming the file and line in your reply, not instead of it. Call it once per place you want the user to look at, for the most relevant place first.

The file opens in front without taking the keyboard from the user. Pass a path relative to the working directory or an absolute one.`

export function registerEditor(on: On) {
  on('session.start', async ($, e, next) => {
    const events = await eventsFifo($)
    if (events !== undefined) {
      await $.tool.register({
        name: TOOL,
        description: DESCRIPTION,
        isDeferred: false,
        inputSchema: {
          type: 'object',
          properties: {
            path: { type: 'string', description: 'The file to show.' },
            line: { type: 'integer', minimum: 1, description: 'The line to show, counted from 1. Defaults to 1.' },
          },
          required: ['path'],
        },
      })
    }

    return next(e)
  })

  on('tool.run', { tool: 'mcp__claude-tyme-mod__show_in_editor' }, async ($, e) => {
    const events = await eventsFifo($)
    if (events === undefined) {
      return { deny: 'Claude Tyme is not running this session.' }
    }

    const line = typeof e.line === 'number' && e.line >= 1 ? Math.floor(e.line) : 1
    const stat = await $.fs.stat(String(e.path), { resolve: true }).catch(() => undefined)
    if (stat?.kind !== 'file' || stat.realPath === undefined || /[\x00-\x1f]/.test(stat.realPath)) {
      return { deny: `No file at ${String(e.path)}.` }
    }

    const sent = await $.process.run(['/bin/sh', '-c', 'printf "%s\\n" "$1" 1<>"$2"', 'sh', `open;${stat.realPath};${line}`, events])
    if (sent.exitCode !== 0) {
      return { deny: `The editor did not get the file: ${sent.stderr.trim()}` }
    }

    return { result: `Showing ${stat.realPath} at line ${line} in the editor.` }
  })
}

async function eventsFifo($: EngineInterface): Promise<string | undefined> {
  const isTyme = (await $.env.get('CLAUDE_TYME')) !== undefined
  const dir = await $.env.get('CLAUDE_TYME_DIR')
  if (!isTyme || dir === undefined) {
    return undefined
  }

  const events = `${dir}/claude-events`
  const stat = await $.fs.stat(events).catch(() => undefined)
  return stat?.kind === 'other' ? events : undefined
}
