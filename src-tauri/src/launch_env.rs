//! Where a terminal program is looked up, and the environment it starts in
//! (D181).
//!
//! The app's own environment is the wrong answer to both. It is a copy made
//! when the app started, so a CLI installed since is not on it. And on macOS
//! an app opened from the Finder or the Dock never sees the user's shell
//! setup: its PATH is `/usr/bin:/bin:/usr/sbin:/sbin`, and it has no `TERM`
//! and no locale. An embedded terminal that inherits that cannot find
//! `claude`, shows no colour, and prints Chinese file names as `?????`.
//!
//! So the PATH is read from where the user actually keeps it, and read again
//! whenever a view asks:
//!
//! - **macOS and Linux**: the login shell is asked (`$SHELL -l -i -c …`), the
//!   way VS Code does it. This runs the user's rc files, which is exactly what
//!   opening a terminal does. Only PATH is taken from the answer.
//! - **Windows**: the registry. `portable-pty` already rebuilds a child's
//!   environment from it, so its answer is reused and children need nothing
//!   more from here; only the lookup was looking at the stale copy.
//!
//! On both, the directories CLI installers use without touching PATH are
//! searched last. Claude Code's own installer is one: it puts `claude` in
//! `~/.local/bin` and only prints a note when that is not on PATH.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use portable_pty::CommandBuilder;

/// What the last read of the user's PATH said.
struct UserPath {
    /// A read has finished, whether or not it got an answer. Launching waits
    /// for the first one only, so a shell that never answers costs one wait
    /// per app run and not one per terminal.
    settled: bool,
    /// The last answer that was one. A failed read keeps the previous.
    value: Option<OsString>,
}

static USER_PATH: Mutex<UserPath> = Mutex::new(UserPath { settled: false, value: None });
/// Held for the length of a read, so two windows asking at once start one
/// shell after the other and `settled_search_path` can wait for a running one.
static READING: Mutex<()> = Mutex::new(());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The search path as far as it is known right now. Never waits for a shell,
/// so a view can draw its first frame from it.
pub fn known_search_path() -> OsString {
    compose(lock(&USER_PATH).value.as_deref())
}

/// Read the user's PATH again, then answer. Can take as long as the user's
/// shell takes to start: call it off the main thread.
pub fn refresh_search_path() -> OsString {
    let _reading = lock(&READING);
    read_and_store();
    known_search_path()
}

/// The search path once the user's PATH has been read at least once. What a
/// launch uses: a tab restored at startup resumes itself within moments, and
/// must not start on the bare PATH because the first read is still running.
/// Later reads are not waited for.
pub fn settled_search_path() -> OsString {
    if !lock(&USER_PATH).settled {
        let _reading = lock(&READING);
        // Whoever held the lock may have just finished the first read.
        if !lock(&USER_PATH).settled {
            read_and_store();
        }
    }
    known_search_path()
}

/// Callers hold `READING`.
fn read_and_store() {
    let read = read_user_path();
    let mut user = lock(&USER_PATH);
    user.settled = true;
    if read.is_some() {
        user.value = read;
    }
}

fn compose(user: Option<&OsStr>) -> OsString {
    let own = std::env::var_os("PATH").unwrap_or_default();
    let user = user.unwrap_or_default();
    // The shell's order wins on Unix, so `git` or `python3` is the one the
    // user's terminal would run. Windows keeps the order it always had and
    // only gains what appeared since the app started.
    let parts = if cfg!(windows) { [own.as_os_str(), user] } else { [user, own.as_os_str()] };
    merge(&parts, installer_dirs())
}

/// Join PATH-formatted lists and extra directories, first occurrence first.
fn merge(parts: &[&OsStr], extra: Vec<PathBuf>) -> OsString {
    let mut seen = HashSet::new();
    let dirs: Vec<PathBuf> = parts
        .iter()
        .flat_map(|part| std::env::split_paths(part))
        .chain(extra)
        .filter(|dir| !dir.as_os_str().is_empty())
        // One directory PATH cannot express must not cost all the others.
        .filter(|dir| std::env::join_paths([dir]).is_ok())
        .filter(|dir| seen.insert(dir.clone()))
        .collect();
    std::env::join_paths(dirs).unwrap_or_default()
}

/// Where CLI installers put programs whether or not PATH lists the place.
fn installer_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let home = std::env::home_dir();
    if let Some(home) = &home {
        dirs.push(home.join(".local").join("bin"));
    }
    #[cfg(windows)]
    if let Some(roaming) = std::env::var_os("APPDATA") {
        dirs.push(PathBuf::from(roaming).join("npm"));
    }
    #[cfg(unix)]
    {
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }
    dirs
}

#[cfg(windows)]
fn read_user_path() -> Option<OsString> {
    CommandBuilder::new("cmd.exe").get_env("PATH").map(OsStr::to_os_string)
}

#[cfg(unix)]
fn read_user_path() -> Option<OsString> {
    // `$SHELL`, else the password database.
    let shell = CommandBuilder::new_default_prog().get_shell();
    login_shell::path(OsStr::new(&shell), login_shell::TIMEOUT)
}

/// Give a terminal child what a terminal would. Windows children already get
/// the registry's environment from `portable-pty`, and ConPTY needs no `TERM`.
#[cfg(windows)]
pub fn apply(_cmd: &mut CommandBuilder, _search_path: &OsStr) {}

/// Give a terminal child what a terminal would.
#[cfg(unix)]
pub fn apply(cmd: &mut CommandBuilder, search_path: &OsStr) {
    cmd.env("PATH", search_path);
    // Set even when inherited: the terminal the child talks to is xterm.js,
    // not whichever one the app itself may have been started from.
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    let has_locale = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .any(|name| cmd.get_env(name).is_some_and(|value| !value.is_empty()));
    if !has_locale {
        // Only the character set. Picking a `LANG` would also pick the
        // language programs speak, which is not ours to choose.
        cmd.env("LC_CTYPE", if cfg!(target_os = "macos") { "UTF-8" } else { "C.UTF-8" });
    }
}

#[cfg(unix)]
mod login_shell {
    use std::ffi::{OsStr, OsString};
    use std::io::Read;
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::mpsc::{channel, RecvTimeoutError};
    use std::time::{Duration, Instant};

    /// Generous, because an rc file that loads nvm or conda takes seconds, and
    /// nothing on screen waits for it except the first launch.
    pub const TIMEOUT: Duration = Duration::from_secs(10);
    /// Printed around the answer: rc files may print things of their own.
    const MARK: &str = "__NEXTUP_PATH__";

    /// The PATH `shell` ends up with after its login and interactive setup, or
    /// `None` if it did not say within `timeout`.
    pub fn path(shell: &OsStr, timeout: Duration) -> Option<OsString> {
        // `printenv` rather than `$PATH`: fish would print a list.
        let script = format!("echo {MARK}; command printenv PATH; echo {MARK}");
        let mut cmd = Command::new(shell);
        cmd.args(["-l", "-i", "-c", &script])
            // No terminal and no input: an rc file that asks a question gets
            // end-of-file instead of hanging, and one that starts tmux in
            // every real terminal can tell this is not one.
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(home) = std::env::home_dir() {
            cmd.current_dir(home);
        }
        // Its own session. An interactive shell otherwise reaches for the
        // terminal `pnpm tauri dev` runs in and is stopped by it for good.
        //
        // SAFETY: `setsid` is async-signal-safe and touches no memory, which
        // is all a `pre_exec` hook may do between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let mut child = cmd.spawn().ok()?;
        let group = child.id() as libc::pid_t;
        let mut stdout = child.stdout.take()?;

        let (tx, rx) = channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = stdout.read(&mut buf) {
                if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                    return;
                }
            }
        });

        let deadline = Instant::now() + timeout;
        let mut out = Vec::new();
        // Stop at the closing mark, not at end-of-file: a background process
        // started by an rc file can hold the pipe open for good.
        let (found, gave_up) = loop {
            if let Some(found) = between_marks(&out) {
                break (Some(found), false);
            }
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(chunk) => out.extend(chunk),
                Err(RecvTimeoutError::Timeout) => break (None, true),
                Err(RecvTimeoutError::Disconnected) => break (None, false),
            }
        };
        if gave_up {
            // SAFETY: signalling a process group we created above; the child
            // has not been waited for, so its id cannot have been reused.
            unsafe { libc::kill(-group, libc::SIGKILL) };
        }
        std::thread::spawn(move || child.wait());
        found
    }

    fn between_marks(out: &[u8]) -> Option<OsString> {
        let find = |from: usize| {
            out[from..].windows(MARK.len()).position(|w| w == MARK.as_bytes()).map(|at| from + at)
        };
        let start = find(0)? + MARK.len();
        let end = find(start)?;
        let answer = out[start..end].trim_ascii();
        (!answer.is_empty()).then(|| OsString::from_vec(answer.to_vec()))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::fs::PermissionsExt;
        use std::path::PathBuf;

        /// A stand-in for the user's shell: `rc` runs first, then the script
        /// it was handed (`-l -i -c <script>` makes that `$4`).
        fn shell(dir: &tempfile::TempDir, rc: &str) -> PathBuf {
            let path = dir.path().join("shell");
            std::fs::write(&path, format!("#!/bin/sh\n{rc}\neval \"$4\"\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        }

        fn ask(rc: &str, timeout: Duration) -> Option<OsString> {
            let dir = tempfile::tempdir().unwrap();
            path(shell(&dir, rc).as_os_str(), timeout)
        }

        const LONG: Duration = Duration::from_secs(20);

        #[test]
        fn takes_the_path_the_rc_files_built_and_ignores_what_they_print() {
            let got = ask("echo welcome; PATH=\"/from/rc:$PATH\"; export PATH", LONG).unwrap();
            let got = got.into_string().unwrap();
            assert!(got.starts_with("/from/rc:"), "got {got:?}");
            assert!(!got.contains("welcome") && !got.contains('\n'), "got {got:?}");
        }

        #[test]
        fn a_question_in_an_rc_file_reads_end_of_file() {
            assert!(ask("read answer; export PATH=\"/asked:$PATH\"", LONG).is_some());
        }

        /// The pipe stays open as long as the background process lives.
        #[test]
        fn a_process_left_running_by_an_rc_file_does_not_delay_the_answer() {
            let started = Instant::now();
            assert!(ask("sleep 15 &", LONG).is_some());
            assert!(started.elapsed() < Duration::from_secs(10), "waited for the leftover");
        }

        #[test]
        fn a_shell_that_hangs_or_is_missing_gives_no_answer() {
            let started = Instant::now();
            assert_eq!(ask("sleep 30", Duration::from_millis(500)), None);
            assert!(started.elapsed() < Duration::from_secs(10), "the timeout did not apply");
            assert_eq!(ask("exit 0", LONG), None);
            assert_eq!(path(OsStr::new("/no/such/shell"), LONG), None);
        }

        /// The shells people really use must accept the flags and the script.
        #[test]
        fn real_shells_answer() {
            for name in ["/bin/zsh", "/bin/bash", "/bin/sh"] {
                if !std::path::Path::new(name).is_file() {
                    continue;
                }
                let got = path(OsStr::new(name), LONG).unwrap_or_else(|| panic!("{name} is silent"));
                assert!(
                    std::env::split_paths(&got).any(|dir| dir == std::path::Path::new("/usr/bin")),
                    "{name} answered {got:?}"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(dirs: &[&str]) -> OsString {
        std::env::join_paths(dirs).unwrap()
    }

    #[test]
    fn merging_keeps_the_first_of_each_directory_and_drops_empty_ones() {
        let user = joined(&["/a", "/b"]);
        let own = joined(&["/b", "", "/c"]);
        let got = merge(&[&user, &own], vec![PathBuf::from("/a"), PathBuf::from("/d")]);
        assert_eq!(got, joined(&["/a", "/b", "/c", "/d"]));
        assert_eq!(merge(&[OsStr::new("")], Vec::new()), OsString::new());
    }

    /// Claude Code's installer does not edit PATH, so its directory has to be
    /// searched even when neither the shell nor the registry mentions it.
    #[test]
    fn the_installer_directory_is_searched_before_any_shell_was_asked() {
        let home = std::env::home_dir().expect("home");
        let wanted = home.join(".local").join("bin");
        assert!(std::env::split_paths(&compose(None)).any(|dir| dir == wanted));
    }

    #[cfg(unix)]
    #[test]
    fn a_child_gets_a_terminal_and_a_character_set() {
        let mut cmd = CommandBuilder::new("true");
        cmd.env_clear();
        apply(&mut cmd, OsStr::new("/x:/y"));
        assert_eq!(cmd.get_env("PATH"), Some(OsStr::new("/x:/y")));
        assert_eq!(cmd.get_env("TERM"), Some(OsStr::new("xterm-256color")));
        assert!(cmd.get_env("LC_CTYPE").is_some_and(|v| v.to_string_lossy().contains("UTF-8")));

        let mut cmd = CommandBuilder::new("true");
        cmd.env_clear();
        cmd.env("LANG", "zh_TW.UTF-8");
        apply(&mut cmd, OsStr::new("/x"));
        assert_eq!(cmd.get_env("LC_CTYPE"), None, "a locale the user has is left alone");
    }
}
