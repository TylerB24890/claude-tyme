#!/bin/sh
[ -n "$TYME_TERM" ] || exit 0
cat > /dev/null
printf '{"terminalSequence":"\\u001b]777;tyme-term;claude;%s\\u0007"}\n' "$1"
