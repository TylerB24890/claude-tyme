#!/bin/sh
input=$(cat)
if [ -n "$CLAUDE_TYME_DIR" ] && [ -p "$CLAUDE_TYME_DIR/claude-events" ]; then
  printf '%s' "$input" > "$CLAUDE_TYME_DIR/status.json.tmp" &&
    mv -f "$CLAUDE_TYME_DIR/status.json.tmp" "$CLAUDE_TYME_DIR/status.json" &&
    { exec 3<>"$CLAUDE_TYME_DIR/claude-events"; printf 'status\n' >&3; exec 3>&-; }
fi
project=$(printf '%s' "$input" | plutil -extract workspace.project_dir raw -o - - 2>/dev/null)
for settings in "$project/.claude/settings.local.json" "$project/.claude/settings.json" "$HOME/.claude/settings.json"; do
  [ -f "$settings" ] || continue
  command=$(plutil -extract statusLine.command raw -o - "$settings" 2>/dev/null) || continue
  case $command in
    *"$CLAUDE_TYME_ZSH_DIR/status.sh"*) exit 0 ;;
  esac
  printf '%s' "$input" | sh -c "$command"
  exit
done
