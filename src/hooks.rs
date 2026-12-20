//! Hooks: scripts run on session events. Events are persisted before their hooks
//! run. A hook that exits 2 blocks the action that triggered it, with its stderr
//! as the reason; any other failure or a timeout is logged and ignored.
use crate::{
    config::{HookDefinition, Settings},
    model::{Event, Session},
};
mod conditions;

use serde_json::json;
use std::{
    env, fs,
    io::{self, Read, Seek, Write},
    os::unix::{fs::OpenOptionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

/// Nesting limit for hooks that trigger further hooks through the CLI.
const MAX_DEPTH: u32 = 8;
/// Largest stderr kept from a hook, in bytes.
const MAX_STDERR: u64 = 64 * 1024;

/// Runs the event's hooks (global, then the agent's) in order. Returns the
/// reason if one blocked; the remaining hooks then do not run.
pub fn fire(settings: &Settings, name: &str, trigger: &Event, session: &Session) -> Option<String> {
    let depth = depth();
    let metadata = std::cell::OnceCell::new();
    let hooks: Vec<_> = settings
        .hooks(name)
        .filter(|hook| {
            hook.conditions.is_empty()
                || hook.matches(metadata.get_or_init(|| json!(session.metadata)))
        })
        .collect();
    if hooks.is_empty() || depth >= MAX_DEPTH {
        return None;
    }
    let mut event = serde_json::to_value(trigger).unwrap_or_default();
    event["name"] = name.into();
    event["event_type"] = event["type"].clone();
    let input = json!({"version": 1, "event": event, "session": session}).to_string();
    hooks.into_iter().find_map(|hook| {
        outcome(
            settings,
            name,
            hook,
            session,
            run(settings, name, hook, &input, session, depth),
        )
    })
}

/// Fires `on-event` for every event from index `from`. Returns the first block.
pub fn fire_events(settings: &Settings, session: &Session, from: usize) -> Option<String> {
    let events = session.events.get(from..).unwrap_or_default();
    events
        .iter()
        .find_map(|event| fire(settings, "on-event", event, session))
}

/// Logs a hook's result; returns its reason when it blocked (exit 2).
fn outcome(
    settings: &Settings,
    name: &str,
    hook: &HookDefinition,
    session: &Session,
    result: io::Result<(ExitStatus, String)>,
) -> Option<String> {
    let fields =
        |extra: serde_json::Value| json!({"event": name, "script": hook.script, "detail": extra});
    let (level, message, blocked) = match &result {
        Ok((status, stderr)) if status.code() == Some(2) => {
            let reason = Some(stderr.trim())
                .filter(|r| !r.is_empty())
                .unwrap_or("no reason given");
            ("warning", "hook blocked", Some(reason.to_owned()))
        }
        Ok((status, _)) if status.success() => ("info", "hook completed", None),
        Ok(_) => ("error", "hook failed", None),
        Err(_) => ("error", "hook failed", None),
    };
    let detail = match result {
        Ok((status, stderr)) => json!({"status": status.code(), "stderr": stderr}),
        Err(error) => json!({"error": error.to_string()}),
    };
    settings.log(&session.metadata.id, level, message, fields(detail));
    blocked
}

/// Nested CLIs may only have write access to the config root. Unlink the
/// private file before writing, and never block on a hook that ignores stdin.
fn hook_input(root: &Path, input: &str) -> io::Result<fs::File> {
    let path = root.join(format!(".orchid-hook-{}", uuid::Uuid::new_v4()));
    let mut file = fs::File::options()
        .create_new(true)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(&path)?;
    fs::remove_file(path)?;
    file.write_all(input.as_bytes())?;
    file.rewind()?;
    Ok(file)
}

/// Runs one hook to completion or timeout, returning its status and stderr.
fn run(
    settings: &Settings,
    name: &str,
    hook: &HookDefinition,
    input: &str,
    session: &Session,
    depth: u32,
) -> io::Result<(ExitStatus, String)> {
    let working_dir = session.metadata.working_dir.as_deref();
    let _stop = HookStop::defer(session, depth)?;
    let mut child = Command::new(executable(settings, &hook.script))
        .current_dir(working_dir.map_or_else(|| settings.root.clone(), PathBuf::from))
        .envs(settings.child_env())
        .env("ORCHID_SESSION_ID", &session.metadata.id)
        .env("ORCHID_HOOK_EVENT", name)
        .env("ORCHID_HOOK_DEPTH", (depth + 1).to_string())
        .stdin(hook_input(&settings.root, input)?)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()?;
    let stderr = capture_stderr(&mut child);
    let timeout = Duration::from_secs(hook.timeout.unwrap_or(30));
    let status = wait(&mut child, timeout, depth + 1)?;
    // A backgrounded grandchild may hold stderr open. Don't wait for it to exit.
    let text = stderr
        .recv_timeout(Duration::from_secs(1))
        .unwrap_or_default();
    Ok((status, text))
}

/// Drain the pipe concurrently so a verbose hook cannot block on stderr.
fn capture_stderr(child: &mut Child) -> mpsc::Receiver<String> {
    let stderr = child.stderr.take();
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut stderr) = stderr {
            let _ = (&mut stderr).take(MAX_STDERR).read_to_string(&mut text);
            let _ = io::copy(&mut stderr, &mut io::sink());
        }
        let _ = sender.send(text);
    });
    receiver
}

/// Reap the hook, killing its entire group on timeout or worker cancellation.
fn wait(child: &mut Child, timeout: Duration, depth: u32) -> io::Result<ExitStatus> {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if STOP_REQUESTED.load(Ordering::Relaxed) || start.elapsed() >= timeout {
            cancel(child, depth);
            return Err(io::Error::new(io::ErrorKind::TimedOut, "hook timed out"));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// A nested CLI belongs to this group but its hook leads a new one. Give the
/// CLI time to relay TERM and clean up that group before we kill the CLI too.
fn cancel(child: &mut Child, depth: u32) {
    // SAFETY: process_group(0) made this unreaped child the group leader.
    // Its PID cannot be reused until after both signals.
    let signal = |sig| unsafe { libc::killpg(child.id() as libc::pid_t, sig) };
    if depth < MAX_DEPTH && signal(libc::SIGTERM) == 0 {
        // These waits overlap. Inner groups escalate first, with several
        // polling intervals per level, well within stop's two-second deadline.
        thread::sleep(Duration::from_millis(60) * (MAX_DEPTH - depth));
    }
    if signal(libc::SIGKILL) != 0 {
        let _ = child.kill();
    }
    let _ = child.wait();
}

// A normal SIGTERM would leave the hook's separate group running. Defer exit
// until the wait loop cleans it up, including in CLIs launched by other hooks.
static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

struct HookStop(libc::sigaction);

impl HookStop {
    /// Workers receive TERM from `stop`, nested CLIs from the enclosing hook.
    fn defer(session: &Session, depth: u32) -> io::Result<Option<Self>> {
        if depth == 0 && session.metadata.pid != Some(std::process::id()) {
            return Ok(None);
        }
        extern "C" fn request_stop(_: libc::c_int) {
            STOP_REQUESTED.store(true, Ordering::Relaxed);
        }
        // SAFETY: initialize a POSIX signal action with an empty mask and a
        // handler that only performs an atomic store. Save the old action for Drop.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = request_stop as *const () as libc::sighandler_t;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            let mut old = std::mem::MaybeUninit::uninit();
            if libc::sigaction(libc::SIGTERM, &action, old.as_mut_ptr()) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Some(Self(old.assume_init())))
        }
    }
}

impl Drop for HookStop {
    fn drop(&mut self) {
        // SAFETY: defer saved the previous action for this signal.
        unsafe { libc::sigaction(libc::SIGTERM, &self.0, std::ptr::null_mut()) };
        if STOP_REQUESTED.load(Ordering::Relaxed) {
            std::process::exit(128 + libc::SIGTERM);
        }
    }
}

/// Current hook nesting depth, inherited through the environment.
fn depth() -> u32 {
    env::var("ORCHID_HOOK_DEPTH")
        .ok()
        .and_then(|depth| depth.parse().ok())
        .unwrap_or(0)
}

/// Resolves a hook script: paths are relative to the config root; a bare name is
/// a file in the root if executable there, otherwise looked up on PATH.
pub fn executable(settings: &Settings, script: &str) -> PathBuf {
    let path = Path::new(script);
    let local = settings.root.join(path);
    if path.components().count() > 1 || path.is_absolute() || is_executable(&local) {
        local.canonicalize().unwrap_or(local)
    } else {
        path.to_path_buf()
    }
}

/// Whether a path is an executable file.
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}
