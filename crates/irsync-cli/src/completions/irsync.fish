# Tab completion for irsync, printed by `irsync completions`. On each Tab it
# runs `irsync --tab-complete`, which reads irsync's config file and never the
# network. The first line of the answer is `files` when a file can go here; each
# further line is one match.

function __irsync_complete
    set -l typed (commandline -ct)
    set -l answer (command irsync --tab-complete (commandline -opc) "$typed" 2>/dev/null)
    # Files too when irsync has no answer.
    if test "$answer[1]" != -
        if string match -qr -- '^--[^=]+=' "$typed"
            set -l flag (string replace -r -- '=.*' '=' "$typed")
            printf '%s\n' $flag(__fish_complete_path (string replace -r -- '^[^=]*=' '' "$typed"))
        else
            __fish_complete_path "$typed"
        end
    end
    if test (count $answer) -gt 1
        printf '%s\n' $answer[2..-1]
    end
end

complete -c irsync -f -a '(__irsync_complete)'
