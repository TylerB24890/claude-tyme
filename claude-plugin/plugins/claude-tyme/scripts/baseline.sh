#!/bin/sh
[ -n "$CLAUDE_TYME_DIR" ] || exit 0
[ -e "$CLAUDE_TYME_DIR/mod-loaded" ] && exit 0
path=$(plutil -extract tool_input.file_path raw -o - - 2>/dev/null) || exit 0
case "$path" in
  */..|*/../*) exit 0 ;;
  /*) ;;
  *) exit 0 ;;
esac
dir=$(dirname "$path")
while [ ! -d "$dir" ]; do
  dir=$(dirname "$dir")
done
git -C "$dir" rev-parse --is-inside-work-tree > /dev/null 2>&1 && exit 0
copy="$CLAUDE_TYME_DIR/baseline$path"
[ -e "$copy" ] && exit 0
mkdir -p "$(dirname "$copy")" || exit 0
if [ -f "$path" ]; then
  cp "$path" "$copy"
else
  : > "$copy"
  created="$CLAUDE_TYME_DIR/created$path"
  mkdir -p "$(dirname "$created")" && : > "$created"
fi
exit 0
