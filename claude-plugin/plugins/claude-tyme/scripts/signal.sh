#!/bin/sh
[ -n "$CLAUDE_TYME" ] || exit 0
cat > /dev/null
printf '{"terminalSequence":"\\u001b]777;claude-tyme;claude;%s\\u0007"}\n' "$1"
