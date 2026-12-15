import type { Register } from 'claude-code'
import { registerEditor } from './editor.ts'

export const register: Register = on => {
  registerEditor(on)
}
