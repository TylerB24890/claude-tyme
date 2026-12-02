#!/bin/sh
[ -n "$CLAUDE_TYME" ] || exit 0
input=$(cat)
field() {
  printf '%s' "$input" | plutil -extract "$1" raw -o - - 2>/dev/null
}
name=$1
detail=
case "$name" in
  session-start)
    detail=$(field cwd)
    ;;
  stop)
    [ "$(field background_tasks)" -gt 0 ] 2>/dev/null && name=paused
    ;;
  permission)
    preview=$(field tool_input.command || field tool_input.file_path || field tool_input.url || field tool_input.pattern)
    detail=$(printf '%s' "$(field tool_name)${preview:+: $preview}" | tr '\n\t' '  ' | cut -c1-80)
    ;;
  stop-failure)
    detail=$(field error)
    ;;
esac
detail=$(printf '%s' "$detail" | tr -d '\000-\037"\\')
printf '{"terminalSequence":"\\u001b]777;claude-tyme;claude;%s%s\\u0007"}\n' "$name" "${detail:+;$detail}"
