# CommandSpace

A GPU-accelerated terminal emulator built around a global hotkey.

- **Global toggle hotkey** — summon or hide the terminal from anywhere.
- **Tabs** — pin tabs to keep the tab bar visible; the un-pinned tab on the right
  is ephemeral. `Cmd+T` pins the active tab and opens a new ephemeral one.
- **Clipboard history** — backed by a local SQLite database.
- **Settings app** — bindings, window, style, tabs and clipboard options.

CommandSpace is a fork of [Alacritty](https://github.com/alacritty/alacritty). The
`alacritty_terminal` crate and `TERM=alacritty` keep their upstream names.

## Building

```sh
cargo build --release
```

On macOS the release binary is bundled into an application:

```sh
make app   # target/release/osx/CommandSpace.app
make dmg   # target/release/osx/CommandSpace.dmg
```

`make app` bundles the default program (`commandshell`, resolved by `scripts/commandshell-path.sh`)
into `Contents/Resources/bin`, so the app does not depend on the caller's `PATH`.

For development, `scripts/build-and-run.sh` builds the settings app and
CommandSpace, rebuilds the `.app` only when an input changed, and launches it.

## Configuration

Configuration is hot-reloaded from `~/.config/commandspace`:

| File            | Contents                                                |
| --------------- | ------------------------------------------------------- |
| `config.toml`   | Bindings, window, tabs, misc (`dev.toml` in debug)      |
| `alacritty.toml`| Terminal settings, using Alacritty's format             |
| `cb.toml`       | Clipboard logger settings                               |

Logs go to `$TMPDIR/CommandSpace-<pid>.log`; the file is kept when the app exits
with an error.

## License

Apache-2.0.
