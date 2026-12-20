# Press ? at an empty prompt to ask for a command.
#
# The self- prefix makes bracketed-paste-magic treat this widget like self-insert during a paste.
self-boffin-ask() {
    local last_exit=$?
    # Only at an empty primary prompt: not mid-command, in a PS2 continuation, or in vared/select.
    if [[ -n $BUFFER || $CONTEXT != start ]]; then
        zle self-insert
        return
    fi

    # boffin draws on the terminal itself. Its stdout is an action on the first line, then the command.
    local out
    out=$(BOFFIN_LAST_EXIT=$last_exit BOFFIN_LAST_COMMAND=${history[$((HISTCMD - 1))]-} \
        command boffin ask --hook </dev/tty)

    case $out in
        run$'\n'*)
            BUFFER=${out#*$'\n'}
            CURSOR=$#BUFFER
            zle reset-prompt
            zle accept-line
            ;;
        edit$'\n'*)
            BUFFER=${out#*$'\n'}
            CURSOR=$#BUFFER
            zle reset-prompt
            ;;
        keep|keep$'\n'*)
            # Something was left on screen: start a new prompt below it, with any command on it.
            zle -I
            [[ $out == keep ]] || BUFFER=${out#*$'\n'}
            CURSOR=$#BUFFER
            ;;
        *)
            zle reset-prompt
            ;;
    esac
}

zle -N self-boffin-ask
bindkey -M emacs '?' self-boffin-ask
bindkey -M viins '?' self-boffin-ask
