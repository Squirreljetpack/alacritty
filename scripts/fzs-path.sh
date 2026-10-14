#!/usr/bin/env bash
#
# Print the fzs binary to bundle into CommandSpace.app.
#
# Preference order:
#   1. $FZS_BINARY (explicit override)
#   2. the sibling `fzs` checkout's release build
#   3. an already installed ~/.cargo/bin/fzs
#   4. `cargo install fzs` (the crate is not published yet)

set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$script_dir/.." && pwd)"

resolve() {
	local candidate="$1"
	[[ -n "$candidate" && -x "$candidate" ]] || return 1
	printf '%s/%s\n' "$(cd "$(dirname "$candidate")" && pwd)" "$(basename "$candidate")"
}

for candidate in "${FZS_BINARY:-}" "$repo_root/../fzs/target/release/fzs" "$HOME/.cargo/bin/fzs"; do
	if resolved="$(resolve "$candidate")"; then
		echo "$resolved"
		exit 0
	fi
done

echo "==> fzs not found in the sibling checkout or ~/.cargo/bin, running 'cargo install fzs'" >&2
cargo install fzs >&2 || true

if resolved="$(resolve "$HOME/.cargo/bin/fzs")"; then
	echo "$resolved"
	exit 0
fi

echo "error: could not locate fzs; build it in the sibling checkout or install it" >&2
exit 1
