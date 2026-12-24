//! Paths printed in a terminal session's output (D178).
//!
//! The terminal view finds path-shaped text in what a session printed and asks
//! here which of it names something that exists. Only those become links, and a
//! click reveals the item in the OS file manager — the opener plugin's reveal,
//! which selects the item and never opens it. Checking existence first is what
//! keeps `and/or`, `e.g.` and `1.2.0` from being underlined.
//!
//! # The shape check is a security boundary
//!
//! The strings come from terminal output: whatever the program, or a file it
//! printed, chose to write. Asking whether a path exists *touches* it, and on
//! Windows touching `\\host\share\x` is an SMB connection that hands the user's
//! NTLM credentials to `host` — on hover, before any click. So a candidate that
//! could name the network is refused before the filesystem is asked anything
//! (`local_shape`):
//! - anything starting with two separators: `\\host`, `//host`, `\\?\UNC\…`,
//!   `\\.\pipe\…`;
//! - on Windows, anything starting with one separator — `\??\UNC\host\…` is an
//!   NT path the Win32 layer passes straight through — and any colon other than
//!   a drive letter's (`C:foo` is drive-relative, `a.txt:s` is a stream).
//!
//! What is left is a path relative to the session's directory, or one absolute
//! on a drive (Windows) or from `/` (elsewhere). The resolved result goes
//! through the same check again, so normalisation cannot turn a local-looking
//! string into a device or network path. A mapped network drive (`Z:\`) still
//! reaches the network: that mapping is the user's own, made outside this app.

use std::path::{Component, Path, PathBuf};

/// Candidates looked at per call; the rest come back `None`. The view sends
/// what one hovered line holds (at most 16 path-shaped runs, four readings
/// each — lib/termLinks.ts), so this only bounds a caller that sends more.
pub const MAX_CANDIDATES: usize = 64;

/// Longer than any path a terminal line plausibly holds; refused unexamined.
const MAX_LEN: usize = 1024;

/// One answer per candidate, in order: the absolute path when the candidate
/// names something that exists, `None` when it does not or is not a local path.
/// Relative candidates resolve against `root`, the session's directory — not a
/// jail: `../other/x` names a real place and is answered like any other.
pub fn resolve(root: &Path, candidates: &[String]) -> Vec<Option<String>> {
    candidates
        .iter()
        .enumerate()
        .map(|(i, c)| {
            if i >= MAX_CANDIDATES {
                return None;
            }
            resolve_one(root, c).map(|p| p.to_string_lossy().into_owned())
        })
        .collect()
}

fn resolve_one(root: &Path, candidate: &str) -> Option<PathBuf> {
    if !local_shape(candidate) {
        return None;
    }
    let path = Path::new(candidate);
    let joined = if path.is_absolute() { path.to_path_buf() } else { root.join(path) };
    // On Windows `absolute` is GetFullPathNameW, which already folds `.` and
    // `..` — and could turn a reserved name into `\\.\CON`, hence the second
    // shape check. Elsewhere it only prefixes the cwd, so `fold` does the rest:
    // the tooltip should show the real place, not `src/views/../../README.md`.
    let full = fold(&std::path::absolute(&joined).ok()?);
    if !local_shape(&full.to_string_lossy()) {
        return None;
    }
    matches!(full.try_exists(), Ok(true)).then_some(full)
}

/// Drop `.` and resolve `..` by name, without asking the filesystem.
fn fold(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Whether `s` can only name something on this machine (module docs say why
/// this runs before the filesystem is touched).
fn local_shape(s: &str) -> bool {
    if s.is_empty() || s.len() > MAX_LEN || s.contains('\0') {
        return false;
    }
    let b = s.as_bytes();
    let sep = |c: u8| c == b'/' || c == b'\\';
    if b.len() >= 2 && sep(b[0]) && sep(b[1]) {
        return false;
    }
    if !cfg!(windows) {
        return true;
    }
    if sep(b[0]) {
        return false;
    }
    match s.find(':') {
        None => true,
        Some(1) => b[0].is_ascii_alphabetic() && b.len() > 2 && sep(b[2]) && !s[2..].contains(':'),
        Some(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("src/views")).expect("mkdir");
        std::fs::write(dir.path().join("src/views/Terminal.tsx"), b"x").expect("write");
        std::fs::write(dir.path().join("README.md"), b"x").expect("write");
        dir
    }

    fn one(root: &Path, c: &str) -> Option<String> {
        resolve(root, &[c.to_string()]).remove(0)
    }

    #[test]
    fn a_relative_file_resolves_against_the_session_directory() {
        let dir = tree();
        let got = one(dir.path(), "src/views/Terminal.tsx").expect("exists");
        assert_eq!(PathBuf::from(got), std::path::absolute(dir.path().join("src/views/Terminal.tsx")).unwrap());
        assert!(one(dir.path(), "README.md").is_some());
    }

    #[test]
    fn a_directory_counts_too() {
        let dir = tree();
        assert!(one(dir.path(), "src/views").is_some());
        assert!(one(dir.path(), "src/views/").is_some());
    }

    /// The point of asking at all: prose that merely looks like a path.
    #[test]
    fn what_does_not_exist_is_none() {
        let dir = tree();
        for c in ["and/or", "e.g", "1.2.0", "src/views/Missing.tsx", "github.com/a/b"] {
            assert_eq!(one(dir.path(), c), None, "{c}");
        }
    }

    #[test]
    fn an_absolute_path_is_taken_as_is() {
        let dir = tree();
        let abs = dir.path().join("README.md");
        let other = tempfile::tempdir().expect("tempdir");
        assert!(one(other.path(), &abs.to_string_lossy()).is_some());
    }

    #[test]
    fn dot_dot_leaves_the_directory_and_is_folded() {
        let dir = tree();
        let root = dir.path().join("src/views");
        let got = one(&root, "../../README.md").expect("exists");
        assert!(!got.contains(".."), "{got}");
    }

    /// The boundary: none of these may reach the filesystem, because on
    /// Windows the filesystem call would be an SMB connection.
    #[test]
    fn network_shaped_candidates_are_refused_before_any_lookup() {
        for c in [
            r"\\attacker\share\x.md",
            "//attacker/share/x.md",
            r"\\?\UNC\attacker\share\x",
            r"\\.\pipe\x",
            r"\\?\C:\x",
            r"/\attacker\share",
        ] {
            assert!(!local_shape(c), "{c}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_refuses_rooted_drive_relative_and_stream_paths() {
        for c in [r"\??\UNC\attacker\share\x", r"\Windows\x", "/c/my-project/x", "C:foo", "a.txt:stream", r"C:\a:b", "1:/x"] {
            assert!(!local_shape(c), "{c}");
        }
        for c in [r"C:\x\y.md", "C:/x/y.md", r"src\a.ts", "src/a.ts"] {
            assert!(local_shape(c), "{c}");
        }
    }

    #[test]
    fn empty_oversized_and_nul_are_refused() {
        assert!(!local_shape(""));
        assert!(!local_shape(&"a/".repeat(MAX_LEN)));
        assert!(!local_shape("a\0b"));
    }

    #[test]
    fn one_answer_per_candidate_and_the_cap_holds() {
        let dir = tree();
        let many: Vec<String> = (0..MAX_CANDIDATES + 3).map(|_| "README.md".to_string()).collect();
        let got = resolve(dir.path(), &many);
        assert_eq!(got.len(), many.len());
        assert!(got[..MAX_CANDIDATES].iter().all(Option::is_some));
        assert!(got[MAX_CANDIDATES..].iter().all(Option::is_none));
    }
}
