#!/bin/sh
[ -n "$CLAUDE_TYME" ] || exit 0
events="$CLAUDE_TYME_DIR/claude-events"
[ -p "$events" ] || exit 0
[ -e "$CLAUDE_TYME_DIR/mod-loaded" ] && exit 0
input=$(cat)
field() {
  printf '%s' "$input" | plutil -extract "$1" raw -o - - 2>/dev/null
}
preview() {
  field tool_input.command || field tool_input.file_path || field tool_input.url || field tool_input.pattern
}
ids() {
  printf '%s;%s;%s' "$(field tool_use_id)" "$(field agent_id)" "$(field tool_name)"
}
one_line() {
  tr '\n\t' '  ' | cut -c1-80
}
send() {
  printf '%s\n' "$(printf '%s' "$1" | tr -d '\000-\037')" >&3
}
send_tool() {
  send "$1;$(ids);$(printf '%s' "$preview" | one_line)"
}
exec 3<>"$events"
case "$1" in
  session-start)
    cwd=$(field cwd)
    send "session-start${cwd:+;$cwd}"
    [ "$(field source)" = compact ] || send reset
    ;;
  stop)
    if [ "$(field background_tasks)" -gt 0 ] 2>/dev/null; then send paused; else send stop; fi
    ;;
  permission)
    preview=$(preview)
    detail=$(printf '%s' "$(field tool_name)${preview:+: $preview}" | one_line)
    send "permission${detail:+;$detail}"
    send_tool asked
    ;;
  tool-start)
    preview=$(preview)
    send_tool tool-start
    ;;
  tool-done)
    send "tool-done;$(field agent_id)"
    ;;
  denied)
    preview=$(preview)
    send_tool denied
    ;;
  agent-start)
    send "agent-start;$(field agent_id);$(field agent_type)"
    ;;
  agent-stop)
    send "agent-stop;$(field agent_id)"
    ;;
  stop-failure)
    error=$(field error)
    send "stop-failure${error:+;$error}"
    ;;
  *)
    send "$1"
    ;;
esac
