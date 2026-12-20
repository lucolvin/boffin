#!/bin/bash
# Drives the zsh widget in a real terminal (tmux) against fake agents. Needs tmux and zsh.
#
#   cargo build --release && tests/widget.sh
set -u

repo=$(cd "$(dirname "$0")/.." && pwd)
dir=$(mktemp -d)
tm() { tmux -L "boffin-test-$$" "$@"; }
trap 'tm kill-server 2>/dev/null; rm -rf "$dir"' EXIT

mkdir -p "$dir/config/boffin" "$dir/bin" "$dir/state"
ln -s "$repo/target/release/boffin" "$dir/bin/boffin"

# Two-line prompt: the harder case for redrawing in place.
cat >"$dir/.zshrc" <<'E'
PROMPT=$'top-line\n$ '
eval "$(boffin init zsh)"
E
configure() { cat >"$dir/config/boffin/config.toml"; }
cat >"$dir/bin/claude" <<'E'
#!/bin/sh
cat >/dev/null
echo '{"type":"result","is_error":false,"result":"<command>pwd</command>"}'
E
sed 's/pwd/ls/' "$dir/bin/claude" >"$dir/bin/codex"
chmod +x "$dir/bin/claude" "$dir/bin/codex"
custom_config() { configure <<E
agents = ["broken", "fake"]
send_last_command = true
[agent.broken]
command = ["sh", "-c", "echo 'Error: no quota' >&2; exit 1"]
[agent.fake]
command = ["$dir/bin/fake"]
E
}
cat >"$dir/bin/fake" <<E
#!/bin/sh
cat >"$dir/prompt"
case \$(grep '^Request:' "$dir/prompt") in
    *hello*) echo '<command>echo hi-\$((40+2))</command><note>Says hi.</note>' ;;
    *louder*) echo '<command>echo HI-\$((50+2))</command><note>Says HI.</note>' ;;
    *delete*) echo '<command>rm $dir/precious</command><note>Deletes it.</note>' ;;
    *why*) printf '<command></command><note>Because of\nreasons.</note>' ;;
    *slow*) exec sleep 86399 ;;
    *long*) echo '<command></command><note>'; seq -f 'row-%g' 1 60; echo '</note>' ;;
esac
E
chmod +x "$dir/bin/fake"

fails=0
ok() { echo "ok    $1"; }
bad() { echo "FAIL  $1"; tm capture-pane -p -t t | sed 's/^/      |/'; fails=$((fails + 1)); }
check() { local name=$1; shift; if "$@"; then ok "$name"; else bad "$name"; fi; }
screen() { tm capture-pane -p -t t; }
shows() { screen | grep -qE -- "$1"; }
hides() { ! shows "$1"; }
# Waits up to 10s for the screen to show something.
await() { for _ in $(seq 200); do shows "$1" && return; sleep 0.05; done; return 1; }
gone() { for _ in $(seq 200); do hides "$1" && return; sleep 0.05; done; return 1; }
keys() { tm send-keys -t t "$@"; }
type_() { tm send-keys -t t -l -- "$1"; }
fresh() { keys C-c; keys C-l; gone 'mark|hi-|row-|reasons|at an empty prompt|Nothing was'; await '^\$ *$'; }
ask() { keys '?'; await 'ask for a command' && type_ "$1" && await "$1" && keys Enter; }

env -u TMUX HOME="$dir" ZDOTDIR="$dir" XDG_CONFIG_HOME="$dir/config" XDG_STATE_HOME="$dir/state" \
    PATH="$dir/bin:/usr/bin:/bin" "$(command -v tmux)" -L "boffin-test-$$" -f /dev/null \
    new-session -d -s t -x 80 -y 20 "/bin/zsh -d" # without the settings in /etc
tm set -g escape-time 0
await '^\$ *$' || { bad "shell starts"; exit 1; }

keys "?"
check "before setup, ? says so" await "not set up yet"
check "and offers to run it" await "^\\$ boffin setup$"
keys Enter
check "setup lists the agents, selected" eval \
    'await "❯ ◉ 1  claude" && shows "◉ 2  codex" && shows "space select"'
keys Space; await '❯ ◯    claude'; keys Down; await '❯ ◉ 1  codex'; keys Space
await '❯ ◯    codex'; keys Enter
check "setup wants at least one agent" await 'select at least one'
keys Space; await '❯ ◉ 1  codex'; keys Up; await '❯ ◯    claude'; keys Space
await '❯ ◉ 1  claude'; keys S-Down
check "setup reorders them" eval 'await "❯ ◉ 2  claude" && shows "◉ 1  codex"'
keys Enter; await 'at an empty prompt to ask'
check "setup saves the order" \
    grep -qx 'agents = \["codex", "claude"\]' "$dir/config/boffin/config.toml"
check "the list is erased" hides 'space select|◉'
check "setup sees the widget is loaded" shows "zshrc loads boffin"
fresh
sed -i.bak 's/^agents = .*/agents = ["codex"]/' "$dir/config/boffin/config.toml"
type_ 'boffin setup'; keys Enter
check "setup again keeps the selection" eval 'await "❯ ◉ 1  codex" && shows "◯    claude"'
keys Space; keys Escape
check "esc leaves the config alone" eval \
    'await "Nothing was changed" && grep -qx "agents = \[\"codex\"\]" "$dir/config/boffin/config.toml"'
custom_config
fresh

ask 'say hello'
check "suggests a command" await 'enter run'
check "falls back and says why" shows 'broken: Error: no quota → fake'
keys Enter
check "enter runs it" await '^hi-42$'
check "the UI is erased" hides 'Says hi|enter run|no quota'
check "the prompt isn't duplicated" test "$(screen | grep -c '^top-line')" = 2

fresh
ask 'say hello'; await 'enter run'; keys Tab
check "tab puts it on the prompt" await '^\$ echo hi-\$\(\(40\+2\)\)$'
check "tab doesn't run it" hides '^hi-42'

fresh
ask 'say hello'; await 'enter run'; type_ 'louder'; await '↳ louder'; keys Enter
check "a follow-up refines it" await 'echo HI-'
check "the follow-up has context" grep -q '^Earlier request: say hello' "$dir/prompt"
keys Enter
check "the refined command runs" await '^HI-52$'

fresh
touch "$dir/precious"
ask 'delete it'; await 'put on prompt'; keys Enter
check "enter only inserts a risky command" await '^\$ rm '
check "the risky command didn't run" test -e "$dir/precious"

fresh
ask 'why'; await 'enter done'; keys Enter
check "an answer stays above a new prompt" eval 'gone "enter done" && await "reasons\." && shows "^\\$ *$"'

fresh
ask 'slow'; await 'fake [0-9]'; keys Escape
check "esc cancels" gone 'fake [0-9]'
check "cancelling kills the agent" eval '! pgrep -f "sleep 86399" >/dev/null'

fresh
type_ "echo 'mark?'"; keys Enter
check "? types itself mid-command" await '^mark\?$'

fresh
type_ 'false'; keys Enter; await '^\$ false'
ask 'say hello'; await 'enter run'; keys Escape
check "sends the last command and status" \
    grep -q '^Last command (exit status 1): false$' "$dir/prompt"

fresh
type_ 'seq -f mark-%g 40'; keys Enter; await 'mark-40'
ask 'say hello'; await 'enter run'; keys Enter
check "works at the bottom of the screen" eval 'await "^hi-42$" && shows "mark-40" && hides "Says hi"'
check "no stray prompts at the bottom" test "$(screen | grep -c '^top-line')" = 2

fresh
ask 'long'; await 'enter done'
check "a long answer is cut to the screen" shows 'row-60'
keys Enter; gone 'enter done'
check "a long answer is kept in full" \
    test "$(tm capture-pane -p -S - -t t | grep -c '^  row-\|^row-')" -ge 60

top() { tm capture-pane -e -p -t t | grep '╭'; }
moves() { local was; was=$(top); for _ in $(seq "$1"); do [ "$(top)" != "$was" ] && return; sleep 0.05; done; return 1; }
keys '?'
check "the prompt is in a box" eval 'await "ask for a command" && shows "^╭─+╮$" && shows "^│ ✦ +│$"'
check "its border moves" moves 100
type_ 'x'
check "typing goes in the box" await '^│ ✦ x +│$'
check "and it keeps moving" moves 100
keys Escape; await '^\$ *$'
check "the box is erased" hides '[╭│╰]'

fresh
sed -i.bak '1s/^/animations = false\n/' "$dir/config/boffin/config.toml"
grep -q '^animations' "$dir/config/boffin/config.toml" || bad "animations setting written"
keys '?'; await 'ask for a command'
check "animations = false keeps it still" eval '! moves 8'
keys Escape; await '^\$ *$'

log() { XDG_CONFIG_HOME="$dir/config" XDG_STATE_HOME="$dir/state" "$dir/bin/boffin" "$@"; }
for did in 'say hello  ran' 'say hello  put on prompt' 'say hello  refined' 'louder  ran' \
    'delete it  put on prompt' 'why  answered' 'say hello  cancelled'; do
    check "history has: $did" eval 'log history | grep -q "$did · fake"'
done
check "usage counts the agent that failed" eval 'log usage | grep -qE "^ *broken .* 0 +1 "'

echo
[ "$fails" = 0 ] && echo "all passed" || { echo "$fails failed"; exit 1; }
