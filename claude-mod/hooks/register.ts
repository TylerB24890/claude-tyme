import type { Register } from 'claude-code'
import { registerEditor, registerEditorTool } from './editor'
import { eventsFifo } from './send'
import { sessionStarted, signals } from './signals'
import { suggest } from './suggest'

export const register: Register = on => {
  on('session.start', async ($, e, next) => {
    const events = await eventsFifo($)
    await sessionStarted($, events, e.cwd)
    await registerEditorTool($, events)

    return next(e)
  })

  signals(on)
  suggest(on)
  registerEditor(on)
}
