import type { On } from 'claude-code'
import { eventsFifo, oneLine, send } from './send'

export const suggest = (on: On) => {
  on('prompt.suggest', async ($, e, next) => {
    const shown = await next(e)

    const events = await eventsFifo($)
    if (events !== undefined) {
      await send($, events, `suggest;${oneLine(e.text)}`)
    }

    return shown
  })
}
