# Logging Architecture and Code Flow

This document traces logging in CommandSpace from initial configuration and CLI flags,
through logger initialization, message creation, target filtering, multiple sinks,
message-bar integration, config reloads, process exit lifecycle, and the settings app's
Doctor pane diagnostics.

`path:line` references are anchors at the time of writing; treat the names as authoritative.

---

## 1. High-Level Architecture and Subsystems

Logging in CommandSpace spans several collaborating components:

```
┌────────────────────────────────────────────────────────────────────────────────┐
│ CLI Arguments (-v, -q, --print-events)  &  Config File ([debug] log_level)     │
└──────────────────────────────────────┬─────────────────────────────────────────┘
                                       │
                                       ▼
                     ┌───────────────────────────────────┐
                     │   commandspace::logging::Logger   │ (implements log::Log)
                     └─────────────────┬─────────────────┘
                                       │
        ┌──────────────────────────────┼──────────────────────────────┐
        ▼                              ▼                              ▼
┌───────────────┐              ┌───────────────┐              ┌───────────────┐
│ OnDemandLog   │              │    stdout     │              │  Message Bar  │
│ (Temp File)   │              │ (LineWriter)  │              │ (EventLoop)   │
└───────┬───────┘              └───────────────┘              └───────┬───────┘
        │                                                             │
        │ COMMANDSPACE_LOG                                            │ Warning / Error
        ▼                                                             ▼
┌───────────────┐                                             ┌───────────────┐
│ Settings App  │                                             │ In-Window GUI │
│ (Doctor Pane) │                                             │ Banner & PTY  │
└───────────────┘                                             └───────────────┘
```

| Subsystem | Location | Description |
|---|---|---|
| **Logger** | `commandspace/src/logging.rs:69` | Implements `log::Log`. Dispatches filtered records to logfile, stdout, and message bar. |
| **OnDemandLogFile** | `commandspace/src/logging.rs:187` | Manages `CommandSpace-<PID>.log` inside `env::temp_dir()`. Creates file on first write. Sets `COMMANDSPACE_LOG`. |
| **Message Bar Sink** | `commandspace/src/logging.rs:90` | Forwards `Warn` and `Error` logs via `EventLoopProxy` to display persistent notices over the terminal grid. |
| **TemporaryFiles** | `commandspace/src/main.rs:109` | RAII guard deleting the logfile on graceful exit unless `debug.persistent_logging = true` or process exits with error. |
| **CBA Bogger** | `main.rs:137`, `cli/mod.rs:70` | Auxiliary structured tracing via `cli_boilerplate_automation::bog`. |
| **GL Debug Logging** | `commandspace/src/renderer/mod.rs:176` | Attaches `gl::DebugMessageCallback` to pipe OpenGL GPU driver messages into `log::debug!` / `log::info!`. |
| **Doctor Pane** | `commandspace-settings/src-tauri` & UI | Diagnostic interface in the companion settings app for opening logs and inspecting health. |

---

## 2. Configuration and Log Level Resolution

### 2.1 CLI Flags

CLI arguments are defined in `commandspace/src/cli/mod.rs`:

```rust
#[clap(short, conflicts_with("quiet"), action = ArgAction::Count)]
verbose: u8,

#[clap(short, conflicts_with("verbose"), action = ArgAction::Count)]
quiet: u8,

#[clap(long)]
pub print_events: bool,
```

Level resolution (`cli/mod.rs:50`):

| `quiet` | `verbose` | `print_events` | Resulting `LevelFilter` |
|---|---|---|---|
| 0 | 0 | `false` | `LevelFilter::Warn` (Default) |
| 0 | 0 | `true` | `LevelFilter::Info` |
| 0 | 1 | any | `LevelFilter::Info` |
| 0 | 2 | any | `LevelFilter::Debug` |
| 0 | ≥3 | any | `LevelFilter::Trace` |
| 1 | 0 | any | `LevelFilter::Error` |
| ≥2 | 0 | any | `LevelFilter::Off` |

### 2.2 Config File (`config.toml`)

`commandspace_config/src/debug.rs:7`:

```rust
pub struct Debug {
    pub log_level: LevelFilter,
    pub print_events: bool,
    pub persistent_logging: bool,
    pub render_timer: bool,
    pub highlight_damage: bool,
    pub renderer: Option<RendererPreference>,
    pub prefer_egl: bool,
    pub ref_test: bool,
}
```

- Default: `LevelFilter::Warn`.
- Merging (`cli/mod.rs:40`):
  ```rust
  config.debug.print_events |= self.print_events;
  config.debug.log_level = max(config.debug.log_level, self.log_level());
  ```
  CLI verbosity can elevate the config's log level, but does not downgrade it unless quiet flags take precedence.

---

## 3. Initialization Lifecycle

Logger initialization occurs in `commandspace/src/main.rs:135`:

```rust
// 1. Initialize the logger as soon as possible to capture output from other subsystems.
let log_file = logging::initialize(&options, proxy.clone()).expect("Unable to initialize logger");

// 2. Initialize the auxiliary cba bogger.
bog::init_bogger(true, false);
bog::init_filter(options.bog_level());

// 3. Load configuration files.
let (config, general_cfg, mut cb_cfg) = cli::config::load(&mut options);

// 4. Update the global max level from the loaded config.
log::set_max_level(config.debug.log_level);

// 5. Setup automatic RAII cleanup for log file.
let log_cleanup = log_file.filter(|_| !config.debug.persistent_logging);
let mut files = TemporaryFiles { log_file: log_cleanup };
```

### 3.1 `logging::initialize` Details

`commandspace/src/logging.rs:56`:

```rust
pub fn initialize(
    options: &Options,
    event_proxy: EventLoopProxy,
) -> Result<Option<PathBuf>, log::SetLoggerError> {
    log::set_max_level(options.log_level());

    let logger = Logger::new(event_proxy);
    let path = logger.file_path();
    log::set_boxed_logger(Box::new(logger))?;

    Ok(path)
}
```

1. Sets the initial filter to `options.log_level()`.
2. Instantiates `Logger` with an `EventLoopProxy` connected to winit's event loop.
3. Obtains the expected log path from `OnDemandLogFile`.
4. Registers the logger globally via `log::set_boxed_logger`.

---

## 4. Logger Implementation and Dispatch Pipeline

### 4.1 Target Whitelist & Filtering

To prevent noisy dependencies from polluting terminal logs, `Logger::log` filters by crate target:

```rust
const ALLOWED_TARGETS: &[&str] = &[
    LOG_TARGET_CONFIG,    // "commandspace_config"
    LOG_TARGET_WINIT,     // "commandspace_winit_event"
    LOG_TARGET_FILE_ONLY, // "commandspace_file_only"
    "alacritty_terminal",
    env!("CARGO_PKG_NAME"), // "commandspace"
    "crossfont",
    "cba",
];
```

Extra targets can be added at runtime via the environment variable:
`COMMANDSPACE_EXTRA_LOG_TARGETS="target1;target2"`.

`is_allowed_target` (`logging.rs:180`):
- If `log::max_level() == LevelFilter::Trace`, `Error` and `Warn` records from **any** target are allowed through.
- Otherwise, the record's primary target (prefix before `:`) must be in `ALLOWED_TARGETS` or `extra_log_targets()`.

### 4.2 Record Formatting

`create_log_message` (`logging.rs:157`):
- Computes elapsed time since process startup: `[{secs}.{nanos:09}s]`.
- Prefixes severity level and target: `[{secs}.{nanos:09}s] [{level:<5}] [{target}] {message}`.
- Multiline alignment: every subsequent line is indented to match the header width so stack traces and structured dumps stay vertically aligned.

### 4.3 Output Sinks

Inside `Logger::log` (`logging.rs:127`):

1. **Logfile Sink**:
   ```rust
   if let Ok(mut logfile) = self.logfile.lock() {
       let _ = logfile.write_all(message.as_ref());
       if !file_only {
           self.message_bar_log(record, &logfile.path.to_string_lossy());
       }
   }
   ```
2. **Stdout Sink**:
   ```rust
   if !file_only {
       if let Ok(mut stdout) = self.stdout.lock() {
           let _ = stdout.write_all(message.as_ref());
       }
   }
   ```
3. **In-App Message Bar Sink**: Called for `Level::Error` and `Level::Warn`. Emits an
   `EventType::Message(Message)` event into the winit event loop with the message body and the
   `$COMMANDSPACE_LOG` hint.

`file_only` is `true` when the record's target is `LOG_TARGET_FILE_ONLY`. Such records write only
to the logfile, never to stdout or the message bar. Clipboard store failures use this target so
they stay discoverable in the log without cluttering the terminal.

---

## 5. Log File Lifecycle and Temporary Files

### 5.1 On-Demand Creation

`OnDemandLogFile` (`logging.rs:187`):
- On creation:
  ```rust
  let mut path = env::temp_dir();
  path.push(format!("CommandSpace-{}.log", process::id()));
  unsafe { env::set_var(ALACRITTY_LOG_ENV, path.as_os_str()) };
  ```
  Sets `COMMANDSPACE_LOG` in the environment so child processes and settings inspectors inherit the exact log path.
- Lazy file open:
  The file is **not** created on disk until the first record is actually written. This avoids littering `/tmp` with empty files when running clean, quiet sessions.
- Self-healing:
  If the log file is deleted on disk while CommandSpace is running, the next write detects `!self.path.exists()` and re-creates the file.

### 5.2 Deletion & Error Preservation (`TemporaryFiles`)

`commandspace/src/main.rs:109`:
```rust
struct TemporaryFiles {
    log_file: Option<PathBuf>,
}

impl Drop for TemporaryFiles {
    fn drop(&mut self) {
        if let Some(log_file) = &self.log_file {
            let _ = fs::remove_file(log_file);
        }
    }
}
```

- **Graceful exit**: When `persistent_logging = false` (default) and `processor.run()` exits cleanly, `Drop` unlinks the log file from `/tmp`.
- **Exit with error**:
  ```rust
  if let Err(err) = &result {
      log::error!("{err}");
      if let Some(log_file) = files.log_file.take() {
          log::error!("Log file kept at {}", log_file.display());
      }
  }
  ```
  Calling `files.log_file.take()` disarms the `Drop` cleaner, ensuring the error log is retained for user diagnosis.
- **Persistent logging**:
  If `debug.persistent_logging = true`, `files.log_file` is initialized to `None`, so `Drop` never unlinks the file.

---

## 6. Message Bar and Config Reload Flow

### 6.1 Pre-Window Log Replay

Errors and warnings occurring during early startup before the first window is created are buffered in `Processor::drain_pre_window_logs` (`event.rs:225`):
- When the first `WindowContext` is created, buffered messages are replayed into its `message_buffer`.
- The user sees startup warnings in the GUI banner as soon as the window maps.

### 6.2 Config Reload Clearing

During runtime config reloads (`event.rs:408`):
- If `try_load_ui_config` succeeds:
  `self.clear_config_messages()` removes all notices with target `LOG_TARGET_CONFIG` from every window's message bar.
- If `try_load_ui_config` fails:
  `log::warn!(target: LOG_TARGET_CONFIG, "Config reload skipped, invalid configuration: {err}")` is posted once to the message bar until fixed.

---

## 7. Diagnostics and Companion App (Doctor Pane)

The settings application (`commandspace-settings`) connects to the logging subsystem via Tauri IPC:

1. **Path Resolution** (`src-tauri/src/lib.rs:200`):
   - Reads `COMMANDSPACE_LOG` environment variable.
   - If not set (settings app launched independently), scans `std::env::temp_dir()` for `CommandSpace-*.log` and selects the most recently modified file.
2. **Directory & File Opening**:
   - Spawns OS handler (`xdg-open` on Linux, `open` on macOS, `explorer` on Windows).
   - Opening the containing directory allows inspecting historical and current session logs.
3. **Multi-file Considerations in `/tmp`**:
   - Each active CommandSpace PID creates its own file (`CommandSpace-<PID>.log`).
   - Retained crash logs or sessions run with `persistent_logging = true` persist across reboots or until OS temp cleaning runs.
