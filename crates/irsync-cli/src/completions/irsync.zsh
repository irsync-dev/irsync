#compdef irsync
# Tab completion for irsync, printed by `irsync completions`. On each Tab it
# runs `irsync --tab-complete`, which reads irsync's config file and never the
# network. The first line of the answer is `files` when a file can go here; each
# further line is one match.

_irsync() {
    local -a answer hosts others
    answer=("${(@f)$(command irsync --tab-complete "${(@Q)words[1,CURRENT-1]}" "${(Q)PREFIX}" 2>/dev/null)}")
    # No space after a server's colon: the path comes next.
    hosts=("${(@M)answer[2,-1]:#*:}")
    others=("${(@)answer[2,-1]:#*:}")
    # Files too when irsync has no answer.
    local files=1 ret=1
    [[ $answer[1] == - ]] && files=0
    (( $#hosts )) && [[ -n $hosts[1] ]] && compadd -S '' -a hosts && ret=0
    (( $#others )) && [[ -n $others[1] ]] && compadd -a others && ret=0
    if (( files )); then
        [[ $PREFIX == --*=* ]] && compset -P '*='
        _files && ret=0
    fi
    return ret
}

if [ "$funcstack[1]" = "_irsync" ]; then
    _irsync "$@"
else
    compdef _irsync irsync
fi
