import type { On } from 'claude-code'
import { eventsFifo, oneLine, send } from './send'

/** Inside Claude Tyme the suggestion shows in the app's own input box, so Claude's box doesn't show it too. */
export const suggest = (on: On) => {
  on('prompt.suggest', async ($, e, next) => {
    const events = await eventsFifo($)
    if (events === undefined) {
      return next(e)
    }

    await send($, events, `suggest;${oneLine(e.text)}`)

    return { isShown: false }
  })
}
