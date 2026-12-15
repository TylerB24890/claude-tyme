import type { EngineInterface } from 'claude-code'

/** Opened read-write like the shell plugin's signal.sh, so the write never waits on a reader; a path that is no FIFO gets nothing. */
const SEND = '[ -p "$1" ] || exit 0; exec 3<>"$1"; cat >&3'

/** The tab's events FIFO, when this session runs in a Claude Tyme tab. */
export async function eventsFifo($: EngineInterface): Promise<string | undefined> {
  const isTyme = (await $.env.get('CLAUDE_TYME')) !== undefined
  const dir = await $.env.get('CLAUDE_TYME_DIR')
  if (!isTyme || !dir) {
    return undefined
  }

  const events = `${dir}/claude-events`
  const stat = await $.fs.stat(events).catch(() => undefined)
  return stat?.kind === 'other' ? events : undefined
}

export async function send($: EngineInterface, events: string, line: string) {
  return $.process.run(['/bin/sh', '-c', SEND, 'sh', events], { stdin: `${line}\n` })
}

export function oneLine(text: string) {
  return text.replace(/[\u0000-\u001f\u007f]+/g, ' ').trim()
}
