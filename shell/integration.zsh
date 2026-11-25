_tyme_term_precmd() {
  print -rl -- ${(k)aliases} ${(k)functions} ${(k)builtins} ${(k)reswords} ${(k)commands} >| "$TYME_TERM_DIR/names"
  print -r -- "$PATH" >| "$TYME_TERM_DIR/path"
  bindkey -M emacs '^[[9999~' _tyme_term_submit
  bindkey -M viins '^[[9999~' _tyme_term_submit
  bindkey -M vicmd '^[[9999~' _tyme_term_submit
  printf '\e]777;tyme-term;cwd;%s\a' "${PWD//[[:cntrl:]]/}"
  printf '\e]777;tyme-term;prompt\a'
}

_tyme_term_preexec() {
  local words=(${(z)3})
  while [[ $words[1] == *=* ]]; do shift words; done
  printf '\e]777;tyme-term;exec;%s\a' "${words[1]//[[:cntrl:]]/}"
}

_tyme_term_submit() {
  BUFFER=$(<"$TYME_TERM_DIR/submit")
  printf '\e]777;tyme-term;submitted\a'
  zle accept-line
}

zle -N _tyme_term_submit
autoload -Uz add-zsh-hook
add-zsh-hook precmd _tyme_term_precmd
add-zsh-hook preexec _tyme_term_preexec
