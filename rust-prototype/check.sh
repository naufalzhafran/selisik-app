#!/bin/sh
# Builds once, then runs every check at the same time. Opens no window.
cd "$(dirname "$0")" || exit 1
cargo test --no-run --message-format=short 2>&1 | grep -E '(error|warning)|Executable' || true
bin=$(cargo test --no-run --message-format=json 2>/dev/null | grep -o '"executable":"[^"]*screens-[^"]*"' | cut -d'"' -f4)
out=$(mktemp -d); pids=""
cargo test --lib -q > "$out/unit" 2>&1 & pids="$pids $!"
for t in ${*:-grid_mouse grid_keyboard grid_edit grid_resize editor_completion editor_multiple_cursors editor_vim}; do
  "$bin" "$t" > "$out/$t" 2>&1 & pids="$pids $!"
done
status=0; for p in $pids; do wait "$p" || status=1; done
tail -n 14 "$out"/*; rm -r "$out"; exit $status
