_claude_tyme_precmd() {
  print -rl -- ${(k)aliases} ${(k)functions} ${(k)builtins} ${(k)reswords} ${(k)commands} >| "$CLAUDE_TYME_DIR/names"
  print -r -- "$PATH" >| "$CLAUDE_TYME_DIR/path"
  bindkey -M emacs '^[[9999~' _claude_tyme_submit
  bindkey -M viins '^[[9999~' _claude_tyme_submit
  bindkey -M vicmd '^[[9999~' _claude_tyme_submit
  printf '\e]777;claude-tyme;cwd;%s\a' "${PWD//[[:cntrl:]]/}"
  printf '\e]777;claude-tyme;prompt\a'
}

_claude_tyme_preexec() {
  local words=(${(z)3})
  while [[ $words[1] == *=* ]]; do shift words; done
  printf '\e]777;claude-tyme;exec;%s\a' "${words[1]//[[:cntrl:]]/}"
}

_claude_tyme_submit() {
  BUFFER=$(<"$CLAUDE_TYME_DIR/submit")
  printf '\e]777;claude-tyme;submitted\a'
  zle accept-line
}

zle -N _claude_tyme_submit
autoload -Uz add-zsh-hook
add-zsh-hook precmd _claude_tyme_precmd
add-zsh-hook preexec _claude_tyme_preexec
