#!/usr/bin/env bash
#
# Build the settings app and CommandSpace, then launch it.
#
# `make app` builds the settings app from its checkout and nests it inside the bundle, so the
# terminal finds it relative to its own executable.

set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$script_dir/.." && pwd)"

export COMMANDSPACE_RESEED_THEMES=true

case "$(uname -s)" in
Darwin)
	app_bundle="$repo_root/target/release/osx/CommandSpace.app"

	echo "==> Building $app_bundle"
	make -C "$repo_root" app

	echo "==> Opening $app_bundle"
	open "$app_bundle"
	;;
Linux)
	settings_dir="$HOME/gh/_fzs/commandspace-settings"
	settings_manifest="$settings_dir/src-tauri/Cargo.toml"

	if [[ ! -f "$settings_manifest" ]]; then
		echo "error: settings app not found at $settings_dir" >&2
		echo "hint: it must live where settings_command() looks for it" >&2
		exit 1
	fi

	echo "==> Building settings app ($settings_dir)"
	if [[ ! -d "$settings_dir/node_modules" ]]; then
		npm --prefix "$settings_dir" install
	fi

	# The app embeds dist/ and cargo reruns the app build when dist/ mtimes change, so
	# rebuild the frontend only when an input is newer than the generated index.html.
	if [[ ! -f "$settings_dir/dist/index.html" ]] ||
		[[ -n "$(find \
			"$settings_dir/src" \
			"$settings_dir/public" \
			"$settings_dir/index.html" \
			"$settings_dir/package.json" \
			"$settings_dir/vite.config.js" \
			-newer "$settings_dir/dist/index.html" -print -quit 2>/dev/null)" ]]; then
		npm --prefix "$settings_dir" run build
	else
		echo "==> Frontend unchanged, skipping npm run build"
	fi

	cargo build --release --manifest-path "$settings_manifest"

	binary="$repo_root/target/release/commandspace"

	echo "==> Building $binary"
	cargo build --release --manifest-path "$repo_root/Cargo.toml"

	if pkill -x commandspace 2>/dev/null; then
		echo "==> Waiting for the running CommandSpace to stop"
		for _ in {1..20}; do
			pgrep -x commandspace >/dev/null || break
			sleep 0.1
		done
		pkill -KILL -x commandspace 2>/dev/null || true
	fi

	log_file="${XDG_CACHE_HOME:-$HOME/.cache}/commandspace/build-and-run.log"
	mkdir -p "$(dirname "$log_file")"

	nohup "$binary" >"$log_file" 2>&1 &
	echo "==> Launched $binary (pid $!, log: $log_file)"
	;;
*)
	echo "error: unsupported platform: $(uname -s)" >&2
	exit 1
	;;
esac
