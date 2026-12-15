import type { Register } from 'claude-code'
import { registerEditor } from './editor'
import { suggest } from './suggest'

export const register: Register = on => {
  suggest(on)
  registerEditor(on)
}
