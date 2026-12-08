typeset -g _claude_tyme_token=$CLAUDE_TYME_TOKEN
unset CLAUDE_TYME_TOKEN

_claude_tyme_precmd() {
  print -rl -- ${(k)aliases} ${(k)functions} ${(k)builtins} ${(k)reswords} ${(k)commands} >| "$CLAUDE_TYME_DIR/names"
  print -r -- "$PATH" >| "$CLAUDE_TYME_DIR/path"
  bindkey -M emacs '^[[9999~' _claude_tyme_submit
  bindkey -M viins '^[[9999~' _claude_tyme_submit
  bindkey -M vicmd '^[[9999~' _claude_tyme_submit
  print -r -- "$PWD" >| "$CLAUDE_TYME_DIR/cwd"
  printf '\e]777;claude-tyme;%s;prompt\a' "$_claude_tyme_token"
}

_claude_tyme_preexec() {
  local words=(${(z)3})
  while [[ $words[1] == *=* ]]; do shift words; done
  printf '\e]777;claude-tyme;%s;exec;%s\a' "$_claude_tyme_token" "${words[1]//[[:cntrl:]]/}"
}

_claude_tyme_submit() {
  BUFFER=$(<"$CLAUDE_TYME_DIR/submit")
  printf '\e]777;claude-tyme;%s;submitted\a' "$_claude_tyme_token"
  zle accept-line
}

zle -N _claude_tyme_submit
autoload -Uz add-zsh-hook
add-zsh-hook precmd _claude_tyme_precmd
add-zsh-hook preexec _claude_tyme_preexec

claude() {
  case $1 in
    (accept-program|agents|attach|auth|auto-mode|doctor|gateway|import|install|logs|mcp|plugin|plugins|purge|respawn|rm|setup-token|stop|kill|ultrareview|update|upgrade)
      command claude "$@" ;;
    (*)
      command claude --settings "{\"statusLine\":{\"type\":\"command\",\"command\":\"'$CLAUDE_TYME_ZSH_DIR/status.sh'\"}}" "$@" ;;
  esac
}
