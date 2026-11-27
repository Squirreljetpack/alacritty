//! Screenshot driver for CommandSpace.
//!
//! Starts an Xvfb display, runs CommandSpace with `--show-on-start`, feeds it a
//! small script of keystrokes, grabs the window with ImageMagick `import`, and
//! tears the whole session down again. Unlike wrapping `xvfb-run` in a shell,
//! this owns every child process: a dropped guard, a signal, or the parent
//! process dying takes the whole session with it.

use std::env;
use std::error::Error;
use std::fs::{self, File};
#[cfg(target_os = "linux")]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

const DEFAULT_SCREEN: &str = "2000x1400x24";
const DEFAULT_CLASS: &str = "FistShot";
const WINDOW_TIMEOUT: Duration = Duration::from_secs(40);

static CS_PID: AtomicI32 = AtomicI32::new(0);
static XVFB_PID: AtomicI32 = AtomicI32::new(0);
static REC_PID: AtomicI32 = AtomicI32::new(0);

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn main() {
    if let Err(err) = run() {
        eprintln!("commandspace-shot: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args = Args::parse()?;
    install_signal_handlers();

    if let Some(parent) = args.out.parent() {
        fs::create_dir_all(parent)?;
    }
    if let Some(parent) = args.log.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut session = Session::default();

    let display = match args.display {
        Some(display) => display,
        None => {
            let display = free_display();
            let mut xvfb = Command::new("Xvfb");
            xvfb.arg(format!(":{display}"))
                .args(["-screen", "0", &args.screen, "-nolisten", "tcp"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            pdeathsig(&mut xvfb);
            let child = xvfb
                .spawn()
                .map_err(|err| format!("could not start Xvfb (is it on PATH?): {err}"))?;
            XVFB_PID.store(child.id() as i32, Ordering::SeqCst);
            session.xvfb = Some(child);
            wait_for_display(display, session.xvfb.as_mut().unwrap())?;
            display
        },
    };
    let display_env = format!(":{display}");

    let log = File::create(&args.log)?;
    let mut commandspace = Command::new(&args.bin);
    commandspace
        .arg("--show-on-start")
        .arg("-v")
        // The capture driver owns the keyboard; a global toggle hotkey would
        // steal keys such as ctrl-space from the application under test.
        .env("COMMANDSPACE_SHOT", "1")
        .env("DISPLAY", &display_env)
        .env("LIBGL_ALWAYS_SOFTWARE", "1")
        .env("WINIT_UNIX_BACKEND", "x11")
        .env("GDK_BACKEND", "x11")
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log));
    if let Some(cwd) = &args.cwd {
        commandspace.current_dir(cwd);
    }
    pdeathsig(&mut commandspace);
    let child = commandspace
        .spawn()
        .map_err(|err| format!("could not start {}: {err}", args.bin.display()))?;
    CS_PID.store(child.id() as i32, Ordering::SeqCst);
    session.commandspace = Some(child);

    let window = wait_for_window(&display_env, &args.class, &mut session)?;
    xdotool(&display_env, &["windowfocus", "--sync", &window])
        .or_else(|_| xdotool(&display_env, &["windowactivate", "--sync", &window]))
        .map_err(|err| format!("could not focus window {window}: {err}"))?;
    // Xvfb has no window manager; pin the window so x11grab and import share
    // an unambiguous origin even if winit centred it.
    let _ = xdotool(&display_env, &["windowmove", &window, "0", "0"]);
    sleep(Duration::from_millis(150));

    sleep(args.settle);

    let mut recorder = match &args.record {
        Some(path) => Some(Recorder::start(&display_env, &window, path)?),
        None => None,
    };

    for input in &args.inputs {
        match input {
            Input::Key(key) => {
                run_checked(xdotool(&display_env, &["key", "--window", &window, key]))?;
            },
            Input::Text(text) => {
                let delay = args.key_delay.as_millis().max(1).to_string();
                run_checked(xdotool(
                    &display_env,
                    &["type", "--window", &window, "--delay", &delay, text],
                ))?;
            },
            Input::Sleep(seconds) => sleep(Duration::from_secs_f64(*seconds)),
        }
        if !matches!(input, Input::Sleep(_)) {
            sleep(args.key_delay);
        }
    }

    sleep(args.post_delay);

    if let Some(recorder) = recorder.as_mut() {
        recorder.finish()?;
    }

    let import = Command::new("import")
        .env("DISPLAY", &display_env)
        .args(["-window", &window])
        .arg(&args.out)
        .output()
        .map_err(|err| format!("could not run ImageMagick import: {err}"))?;
    if !import.status.success() {
        return Err(format!("import failed: {}", String::from_utf8_lossy(&import.stderr)).into());
    }
    if !args.out.exists() {
        return Err(format!("import reported success but {} is missing", args.out.display()).into());
    }

    session.cleanup();
    println!("{}", args.out.display());
    Ok(())
}

#[derive(Default)]
struct Session {
    commandspace: Option<Child>,
    xvfb: Option<Child>,
}

impl Session {
    fn cleanup(&mut self) {
        terminate(self.commandspace.take());
        terminate(self.xvfb.take());
        CS_PID.store(0, Ordering::SeqCst);
        XVFB_PID.store(0, Ordering::SeqCst);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cleanup();
    }
}

fn terminate(child: Option<Child>) {
    let Some(mut child) = child else { return };
    if let Ok(Some(_)) = child.try_wait() {
        return;
    }
    unsafe {
        libc::kill(child.id() as i32, libc::SIGTERM);
    }
    for _ in 0..40 {
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        sleep(Duration::from_millis(25));
    }
    let _ = child.kill();
    let _ = child.wait();
}

struct Recorder {
    child: Option<Child>,
    path: PathBuf,
}

impl Recorder {
    fn start(display: &str, window: &str, path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let (x, y, width, height) = window_geometry(display, window)?;
        let input = format!("{display}.0+{x},{y}");
        let size = format!("{width}x{height}");
        let mut ffmpeg = Command::new("ffmpeg");
        ffmpeg
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "x11grab",
                "-framerate",
                "15",
                "-draw_mouse",
                "0",
                "-video_size",
                &size,
                "-i",
                &input,
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit());
        pdeathsig(&mut ffmpeg);
        let child = ffmpeg
            .spawn()
            .map_err(|err| format!("could not start ffmpeg (is it on PATH?): {err}"))?;
        REC_PID.store(child.id() as i32, Ordering::SeqCst);
        Ok(Self { child: Some(child), path: path.to_path_buf() })
    }

    fn finish(&mut self) -> Result<()> {
        let Some(mut child) = self.child.take() else {
            return Ok(());
        };
        let pid = child.id() as i32;
        unsafe {
            libc::kill(pid, libc::SIGINT);
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if child.try_wait()?.is_some() {
                REC_PID.store(0, Ordering::SeqCst);
                return self.verify();
            }
            sleep(Duration::from_millis(25));
        }
        let _ = child.kill();
        let _ = child.wait();
        REC_PID.store(0, Ordering::SeqCst);
        self.verify()
    }

    fn verify(&self) -> Result<()> {
        let len = fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        if len == 0 {
            return Err(format!("ffmpeg wrote no data to {}", self.path.display()).into());
        }
        Ok(())
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

fn window_geometry(display: &str, window: &str) -> Result<(i64, i64, u32, u32)> {
    let output = xdotool(display, &["getwindowgeometry", "--shell", window])?;
    let text = String::from_utf8_lossy(&output.stdout);
    let mut x = None;
    let mut y = None;
    let mut width = None;
    let mut height = None;
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let Ok(value) = value.trim().parse::<i64>() else {
            continue;
        };
        match key {
            "X" => x = Some(value),
            "Y" => y = Some(value),
            "WIDTH" => width = Some(value),
            "HEIGHT" => height = Some(value),
            _ => {},
        }
    }
    let (Some(x), Some(y), Some(width), Some(height)) = (x, y, width, height) else {
        return Err("xdotool did not report the window geometry".into());
    };
    if width <= 0 || height <= 0 {
        return Err("window has no area".into());
    }
    Ok((x, y, width as u32, height as u32))
}

#[cfg(target_os = "linux")]
fn pdeathsig(command: &mut Command) {
    unsafe {
        command.pre_exec(|| {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[cfg(not(target_os = "linux"))]
fn pdeathsig(_command: &mut Command) {}

extern "C" fn on_signal(_: libc::c_int) {
    let commandspace = CS_PID.load(Ordering::SeqCst);
    let xvfb = XVFB_PID.load(Ordering::SeqCst);
    let recorder = REC_PID.load(Ordering::SeqCst);
    if commandspace > 0 {
        unsafe {
            libc::kill(commandspace, libc::SIGKILL);
        }
    }
    if xvfb > 0 {
        unsafe {
            libc::kill(xvfb, libc::SIGKILL);
        }
    }
    if recorder > 0 {
        unsafe {
            libc::kill(recorder, libc::SIGKILL);
        }
    }
    unsafe {
        libc::_exit(128);
    }
}

fn install_signal_handlers() {
    let handler = on_signal as *const () as libc::sighandler_t;
    unsafe {
        libc::signal(libc::SIGINT, handler);
        libc::signal(libc::SIGTERM, handler);
        libc::signal(libc::SIGHUP, handler);
    }
}

fn free_display() -> u32 {
    (99..=999)
        .find(|display| {
            !Path::new(&format!("/tmp/.X11-unix/X{display}")).exists()
                && !Path::new(&format!("/tmp/.X{display}-lock")).exists()
        })
        .expect("no free X display")
}

fn wait_for_display(display: u32, xvfb: &mut Child) -> Result<()> {
    let socket = format!("/tmp/.X11-unix/X{display}");
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if Path::new(&socket).exists() {
            return Ok(());
        }
        if let Some(status) = xvfb.try_wait()? {
            return Err(
                format!("Xvfb exited before display :{display} was ready ({status})").into()
            );
        }
        sleep(Duration::from_millis(50));
    }
    Err(format!("Xvfb did not create {socket} in time").into())
}

fn wait_for_window(display: &str, class: &str, session: &mut Session) -> Result<String> {
    let deadline = Instant::now() + WINDOW_TIMEOUT;
    loop {
        if let Some(status) = session.commandspace.as_mut().unwrap().try_wait()? {
            return Err(format!(
                "commandspace exited before opening a window ({status}); log: see --log"
            )
            .into());
        }
        if let Ok(output) = xdotool(display, &["search", "--onlyvisible", "--class", class]) {
            if let Some(window) = String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(str::trim)
                .rfind(|line| !line.is_empty())
            {
                return Ok(window.to_string());
            }
        }
        if Instant::now() >= deadline {
            return Err(
                format!("no window with class {class} appeared in {WINDOW_TIMEOUT:?}").into()
            );
        }
        sleep(Duration::from_millis(250));
    }
}

fn xdotool(display: &str, args: &[&str]) -> Result<Output> {
    let output = Command::new("xdotool")
        .env("DISPLAY", display)
        .args(args)
        .output()
        .map_err(|err| format!("could not run xdotool: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "xdotool {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(output)
}

fn run_checked(result: Result<Output>) -> Result<()> {
    result.map(|_| ())
}

#[derive(Debug)]
enum Input {
    Key(String),
    Text(String),
    Sleep(f64),
}

impl Input {
    fn parse(value: &str) -> Result<Self> {
        let (kind, rest) = value.split_once(':').ok_or_else(|| {
            format!("input {value:?} must be key:NAME, text:TEXT, or sleep:SECONDS")
        })?;
        match kind {
            "key" if !rest.is_empty() => Ok(Self::Key(rest.to_string())),
            "text" => Ok(Self::Text(rest.to_string())),
            "sleep" => Ok(Self::Sleep(
                rest.parse().map_err(|_| format!("sleep value {rest:?} is not a number"))?,
            )),
            _ => Err(format!("unknown input type {kind:?}").into()),
        }
    }
}

struct Args {
    out: PathBuf,
    bin: PathBuf,
    log: PathBuf,
    class: String,
    cwd: Option<PathBuf>,
    screen: String,
    display: Option<u32>,
    record: Option<PathBuf>,
    settle: Duration,
    key_delay: Duration,
    post_delay: Duration,
    inputs: Vec<Input>,
}

impl Args {
    fn parse() -> Result<Self> {
        let mut out = None;
        let mut bin = env::var_os("COMMANDSPACE_BIN").map(PathBuf::from);
        let mut log = None;
        let mut class = DEFAULT_CLASS.to_string();
        let mut cwd = None;
        let mut screen = DEFAULT_SCREEN.to_string();
        let mut display = None;
        let mut record = None;
        let mut settle = 2.5;
        let mut key_delay = 0.45;
        let mut post_delay = 0.8;
        let mut inputs = Vec::new();

        let mut args = env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--out" => out = Some(PathBuf::from(next(&mut args, "--out")?)),
                "--bin" => bin = Some(PathBuf::from(next(&mut args, "--bin")?)),
                "--log" => log = Some(PathBuf::from(next(&mut args, "--log")?)),
                "--class" => class = next(&mut args, "--class")?,
                "--cwd" => cwd = Some(PathBuf::from(next(&mut args, "--cwd")?)),
                "--screen" => screen = next(&mut args, "--screen")?,
                "--display" => {
                    display = Some(
                        next(&mut args, "--display")?
                            .parse()
                            .map_err(|_| "--display must be a number")?,
                    )
                },
                "--record" => record = Some(PathBuf::from(next(&mut args, "--record")?)),
                "--settle" => settle = parse_seconds(&next(&mut args, "--settle")?, "--settle")?,
                "--key-delay" => {
                    key_delay = parse_seconds(&next(&mut args, "--key-delay")?, "--key-delay")?
                },
                "--post-delay" => {
                    post_delay = parse_seconds(&next(&mut args, "--post-delay")?, "--post-delay")?
                },
                "--input" => inputs.push(Input::parse(&next(&mut args, "--input")?)?),
                "-h" | "--help" => {
                    print_help();
                    std::process::exit(0);
                },
                other => return Err(format!("unknown argument {other:?}; try --help").into()),
            }
        }

        let out = out.ok_or("--out is required")?;
        let log = log.unwrap_or_else(|| out.with_extension("log"));
        let bin = bin.unwrap_or_else(default_binary);
        if !bin.exists() {
            return Err(format!(
                "commandspace binary {} does not exist; pass --bin or set COMMANDSPACE_BIN",
                bin.display()
            )
            .into());
        }

        Ok(Self {
            out,
            bin,
            log,
            class,
            cwd,
            screen,
            display,
            record,
            settle: Duration::from_secs_f64(settle),
            key_delay: Duration::from_secs_f64(key_delay),
            post_delay: Duration::from_secs_f64(post_delay),
            inputs,
        })
    }
}

fn next(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<String> {
    args.next().ok_or_else(|| format!("{flag} needs a value").into())
}

fn parse_seconds(value: &str, flag: &str) -> Result<f64> {
    value
        .parse::<f64>()
        .map_err(|_| format!("{flag} needs a number of seconds, got {value:?}").into())
}

fn default_binary() -> PathBuf {
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join("commandspace");
            if sibling.exists() {
                return sibling;
            }
        }
    }
    PathBuf::from("target/release/commandspace")
}

fn print_help() {
    println!(
        "commandspace-shot --out OUT.png [options] [--input ITEM ...]\n\
         \n\
         Starts Xvfb, runs CommandSpace, feeds inputs, grabs the window, and\n\
         tears the session down again.\n\
         \n\
         Options:\n\
           --out PATH           PNG to write (required)\n\
           --bin PATH           commandspace binary (default: COMMANDSPACE_BIN or sibling)\n\
           --class NAME         window class (default: {DEFAULT_CLASS})\n\
           --cwd PATH           working directory for CommandSpace\n\
           --screen WxHxD       Xvfb screen (default: {DEFAULT_SCREEN})\n\
           --display N          use an existing display instead of starting Xvfb\n\
           --settle SECONDS     wait after the window appears (default: 2.5)\n\
           --key-delay SECONDS  delay after each input (default: 0.45)\n\
           --post-delay SEC     delay before capture (default: 0.8)\n\
           --log PATH           CommandSpace stdout/stderr log (default: OUT.log)\n\
           --record PATH        record the session to an MP4\n\
           --input ITEM         key:NAME, text:TEXT, or sleep:SECONDS (repeatable)\n\
           -h, --help           show this help"
    );
}
