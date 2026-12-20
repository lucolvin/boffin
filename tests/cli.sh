#!/bin/bash
# Checks setup, ask, history and usage against fake agent CLIs, in a home directory of their own.
#
#   cargo build --release && tests/cli.sh
set -u

repo=$(cd "$(dirname "$0")/.." && pwd)
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
mkdir -p "$dir/bin"
ln -s "$repo/target/release/boffin" "$dir/bin/boffin"
config=$dir/.config/boffin/config.toml
log=$dir/.local/state/boffin/history.jsonl

boffin() { env -i HOME="$dir" PATH="$dir/bin:/usr/bin:/bin" boffin "$@" </dev/null >"$dir/out" 2>&1; }
fake() { cat >"$dir/bin/$1"; chmod +x "$dir/bin/$1"; }

fails=0
check() {
    local name=$1
    shift
    if "$@"; then echo "ok    $name"; else
        echo "FAIL  $name"
        sed 's/^/      |/' "$dir/out"
        fails=$((fails + 1))
    fi
}
not() { ! "$@"; }
says() { grep -qE -- "$1" "$dir/out"; }

check "ask before setup points to it" eval 'not boffin ask hi && says "Run .boffin setup"'
check "setup without any agent CLI fails" eval 'not boffin setup --yes && says "no agent CLI found"'
check "and writes nothing" eval 'not test -e "$config" && not test -e "$dir/.zshrc"'

fake claude <<'E2'
#!/bin/sh
cat >/dev/null
echo '{"type":"result","is_error":false,"result":"<command>pwd</command><note>Shows it.</note>","usage":{"input_tokens":2000,"output_tokens":10},"total_cost_usd":0.02}'
E2
fake codex <<'E2'
#!/bin/sh
cat >/dev/null
echo '{"type":"item.completed","item":{"type":"agent_message","text":"<command>pwd</command>"}}'
echo '{"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":1}}'
E2
fake gemini <<'E2'
#!/bin/sh
echo 'Error: sign in first' >&2
exit 1
E2
fake grok <<'E2'
#!/bin/sh
exit 127
E2
fake ollama <<'E2'
#!/bin/sh
if [ "$1" = list ]; then
    printf 'NAME ID SIZE MODIFIED\nnomic-embed-text a 1 now\ntiny:1b b 1 now\n'
else
    cat >/dev/null
    [ "$3" = tiny:1b ] && echo '<command>pwd</command>'
fi
E2
fake opencode <<'E2'
#!/bin/sh
E2
printf 'export A=1' >"$dir/.zshrc"

check "setup finds agents" boffin setup --yes
check "it shows who works" eval 'says "✓ claude" && says "✓ codex" && says "✓ ollama"'
check "and who doesn't, and why" eval 'says "✗ gemini.*sign in first" && says "✗ grok.*not installed"'
check "it lists the ones that aren't there" says 'not installed: .*Qwen Code'
check "it names CLIs it won't use" says 'read-only mode: opencode'
check "only working agents are configured" grep -qx 'agents = \["claude", "codex", "ollama"\]' "$config"
check "it says setup can be run again" says "Run .boffin setup. again any time"
check "ollama gets a chat model" grep -q 'model = "tiny:1b"' "$config"
check "the widget is added on a line of its own" eval \
    'grep -qx "export A=1" "$dir/.zshrc" && grep -qx "eval \"\$(boffin init zsh)\"" "$dir/.zshrc"'

sed -i.bak 's/^agents = .*/agents = ["codex"] # mine/; s/^timeout_secs = 30/timeout_secs = 12/' "$config"
boffin setup --yes
check "setup again keeps the order and adds to it" \
    grep -qx 'agents = \["codex", "claude", "ollama"\] # mine' "$config"
check "and other settings" grep -qx 'timeout_secs = 12' "$config"
check "and doesn't add the widget twice" test "$(grep -c 'boffin init' "$dir/.zshrc")" = 1

rm "$dir/.zshrc"
boffin setup
check "without a terminal or --yes, .zshrc is left alone" eval \
    'not test -e "$dir/.zshrc" && says "add this at the end"'
check "doctor" eval 'boffin doctor && says "✓ claude"'

check "no history yet" eval 'boffin history && says "Nothing asked yet"'
check "no usage yet" eval 'boffin usage && says "Nothing asked"'
sed -i.bak 's/^agents = .*/agents = ["claude"]/' "$config"
boffin ask 'where am I'
boffin ask 'second one'
check "history shows questions and commands" eval \
    'boffin history && says Today && says "where am I  printed · claude" && says "❯ pwd"'
check "history -n" eval 'boffin history -n 1 && says "second one" && not says "where am I"'
check "history searches" eval 'boffin history where am && says "where am I" && not says second'
check "only the owner can read the log" eval '[ "$(ls -l "$log" | cut -c1-10)" = "-rw-------" ]'
check "usage adds up" eval 'boffin usage && says "2 questions" && says "claude .* 2 .* 4\.0k +20 +\\\$0\.04"'

sed -i.bak 's/^save_history = true/save_history = false/' "$config"
boffin ask 'a secret'
check "save_history = false" eval 'boffin history && not says secret'
check "history --clear" eval 'boffin history --clear && boffin history && says "Nothing asked yet"'
check "bad arguments are refused" eval 'not boffin history --cleer && not boffin usage --days 0'
check "no colour codes when piped" eval 'boffin doctor && not grep -q "$(printf "\033")" "$dir/out"'

echo
[ "$fails" = 0 ] && echo "all passed" || { echo "$fails failed"; exit 1; }
