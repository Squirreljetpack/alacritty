#!/usr/bin/env bash
#
# Print the commandshell binary to bundle into CommandSpace.app.
#
# Preference order:
#   1. $COMMANDSHELL_BINARY (explicit override)
#   2. the sibling `commandshell` checkout's release build
#   3. an already installed ~/.cargo/bin/commandshell
#   4. `cargo install commandshell` (the crate is not published yet)

set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$script_dir/.." && pwd)"

resolve() {
	local candidate="$1"
	[[ -n "$candidate" && -x "$candidate" ]] || return 1
	printf '%s/%s\n' "$(cd "$(dirname "$candidate")" && pwd)" "$(basename "$candidate")"
}

for candidate in "${COMMANDSHELL_BINARY:-}" "$repo_root/../commandshell/target/release/commandshell" "$HOME/.cargo/bin/commandshell"; do
	if resolved="$(resolve "$candidate")"; then
		echo "$resolved"
		exit 0
	fi
done

echo "==> commandshell not found in the sibling checkout or ~/.cargo/bin, running 'cargo install commandshell'" >&2
cargo install commandshell >&2 || true

if resolved="$(resolve "$HOME/.cargo/bin/commandshell")"; then
	echo "$resolved"
	exit 0
fi

echo "error: could not locate commandshell; build it in the sibling checkout or install it" >&2
exit 1
