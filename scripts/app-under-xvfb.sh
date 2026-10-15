#!/bin/sh
# Run CommandSpace on a headless X server and screenshot the window.
#
# The app is a hotkey terminal, so it needs an X server, a configuration that
# loads, and `--show-on-start` to become visible. This script provides all
# three and writes a PNG of the whole screen, which makes rendering that only
# needs a GPU (Sixel graphics, for instance) checkable without a desktop:
#
#   ./app-under-xvfb.sh /tmp/app.png
#   ./app-under-xvfb.sh /tmp/chafa.png "chafa ~/image.png -f sixels"
#
# The configuration lives in a throwaway home directory, so the config in
# `~/.config/commandspace` is not touched. Software GL takes a few seconds to
# draw the first frame.
#
# Environment:
#   COMMANDSPACE_BIN  binary to run (default: target/debug/commandspace)
#
# The screen is 1600x1000 and the report at the end names the screenshot, the
# config, and the log of the run.
set -eu

cd "$(dirname "$0")/.."

out="${1:?usage: app-under-xvfb.sh <output.png> [command]}"
shift
wait_seconds="${WAIT:-12}"
command="$*"

bin="${COMMANDSPACE_BIN:-target/debug/commandspace}"
case "$bin" in
*release*) config_name=config.toml ;;
*) config_name=dev.toml ;;
esac
if [ ! -x "$bin" ]; then
	echo "building $bin" >&2
	case "$bin" in
	*release*) cargo build --release -p commandspace ;;
	*) cargo build -p commandspace ;;
	esac
fi

home=$(mktemp -d /tmp/commandspace-xvfb.XXXXXX)
mkdir -p "$home/.config/commandspace" "$home/.local/state" "$home/run" "$home/tmp"
chmod 700 "$home/run"
config="$home/.config/commandspace/$config_name"

if [ -n "$command" ]; then
	# The command runs from a script of its own, since quoting it as a TOML
	# string would be a losing game. It is kept alive to keep the tab open.
	printf '#!/bin/sh\n%s\nexec sleep infinity\n' "$command" >"$home/run.sh"
	chmod +x "$home/run.sh"
	printf 'default_command = { program = "/bin/sh", args = ["%s"] }\n' "$home/run.sh" >"$config"
fi

# Xvfb needs a display number that is not taken.
display=99
while [ -e "/tmp/.X11-unix/X$display" ]; do
	display=$((display + 1))
done

export HOME="$home"
export XDG_CONFIG_HOME="$home/.config"
export XDG_DATA_HOME="$home/.local/share"
export XDG_STATE_HOME="$home/.local/state"
export XDG_RUNTIME_DIR="$home/run"
export TMPDIR="$home/tmp"

# The app logs to $TMPDIR/CommandSpace-<pid>.log when it exits with an error.
xvfb-run -n "$display" -s "-screen 0 1600x1000x24" \
	"$bin" --show-on-start -vv >"$home/output.log" 2>&1 &
xvfb_pid=$!
trap 'kill $xvfb_pid 2>/dev/null' EXIT INT TERM

sleep "$wait_seconds"
DISPLAY=":$display" import -window root "$out"
kill "$xvfb_pid" 2>/dev/null

if grep -q "Using default config" "$home/output.log"; then
	echo "the app rejected the generated config, so the default program ran instead" >&2
fi

cat <<EOF
screenshot: $out
config:     $config
log:        $home/output.log
home:       $home
EOF
