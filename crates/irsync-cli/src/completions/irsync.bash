# Tab completion for irsync, printed by `irsync completions`. On each Tab it
# runs `irsync --tab-complete`, which reads irsync's config file and never the
# network. The first line of the answer is `files` when a file can go here; each
# further line is one match.
# shellcheck shell=bash

_irsync() {
    local IFS=$' \t\n'
    local rest=${COMP_LINE:0:COMP_POINT} i word typed cut answer line kind=
    local -a words found
    words=()
    found=()
    # bash splits words at : and = too. Only a space starts a new one here.
    for ((i = 0; i <= COMP_CWORD; i++)); do
        word=${COMP_WORDS[i]}
        if ((i == 0)) || [[ $rest == [[:space:]]* ]]; then
            rest=${rest#"${rest%%[![:space:]]*}"}
            words+=("")
        fi
        ((i < COMP_CWORD)) || word=$rest
        words[${#words[@]} - 1]+=$word
        rest=${rest#"$word"}
    done
    for ((i = 0; i < ${#words[@]}; i++)); do
        case ${words[i]} in
            \"*\" | \'*\') words[i]=${words[i]:1:${#words[i]}-2} ;;
            *) words[i]=${words[i]//\\/} ;;
        esac
    done
    typed=${words[${#words[@]} - 1]}
    COMPREPLY=()
    # A word in quotes is a file, which bash completes by itself.
    if [[ $typed == [\"\']* ]]; then
        compopt +o nospace 2>/dev/null
        return 0
    fi
    answer=$(command irsync --tab-complete "${words[@]}" 2>/dev/null) || answer=files
    # bash puts the match in place of $2, the word after the last : or =.
    cut=${typed%"$2"}
    while IFS= read -r line; do
        if [[ -z $kind ]]; then
            kind=$line
            continue
        fi
        printf -v line %q "${line#"$cut"}"
        [[ $line == *: ]] || line+=" "
        found+=("$line")
    done <<<"$answer"
    # With no name to offer, leave the files to bash, or turn them off. bash
    # 3.2 has no compopt: there the files come from below, and bash offers its
    # own when nothing is found.
    if ((${#found[@]} == 0)); then
        if [[ $kind == files ]]; then
            compopt +o nospace 2>/dev/null && return 0
        else
            compopt +o default +o bashdefault 2>/dev/null
            return 0
        fi
    fi
    if [[ $kind == files ]]; then
        while IFS= read -r line; do
            [[ -n $line ]] || continue
            word=" "
            [[ ! -d ${line/#~\//$HOME/} ]] || word=/
            # A quoted ~ would no longer be the home directory.
            if [[ $line == \~/* ]]; then
                # shellcheck disable=SC2088
                printf -v line '~/%q' "${line:2}"
            else
                printf -v line %q "$line"
            fi
            found+=("$line$word")
        done <<<"$(compgen -f -- "${typed#"$cut"}")"
    fi
    ((${#found[@]} == 0)) || COMPREPLY=("${found[@]}")
}

complete -o nospace -o bashdefault -o default -F _irsync irsync
