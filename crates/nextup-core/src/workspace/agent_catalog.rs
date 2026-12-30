//! App-level agent CLI catalog (D50): which terminal-launchable agent CLIs
//! exist, at `~/.nextup/agents.json`.
//!
//! Presets (Claude Code, Codex, Antigravity, …) are compiled in and immutable
//! — the file stores only custom entries (name + command + args), mirroring the
//! template split (D43: built-ins read-only, customs on disk). `installed`
//! is *computed* at read time by a PATH probe, never stored: whether a CLI
//! exists is a property of the machine, not of the catalog.
//!
//! The PATH to probe is an argument, never `std::env::var("PATH")` (D181).
//! A process's own PATH is frozen when it starts, and on macOS an app opened
//! from the Finder is not even given the user's: it gets the four system
//! directories. Knowing the real one is the desktop shell's job
//! (`src-tauri/src/launch_env.rs`); this crate only walks what it is handed.
//!
//! This catalog only feeds the embedded terminal's launch menu. It is not a
//! trust surface: launching remains human-initiated, and a catalog entry
//! grants nothing an installed CLI does not already have.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{NextUpError, Result};
use crate::workspace::atomic::atomic_write_json;

pub const AGENT_CATALOG_SCHEMA_VERSION: u32 = 1;

/// Preset launch entries. `id` doubles as the terminal session's `agentId`,
/// so these must stay stable once shipped. A new one should contain a
/// character `validate_id` refuses, like the underscore in `antigravity_cli`:
/// a user may long since have added the same CLI by hand under the obvious id,
/// and two entries must never share one. Beside the agent CLIs sits
/// `shell` (D70): not an agent but a plain interactive shell, so a user can
/// open a normal terminal in a workspace without leaving the app — same PTY
/// machinery, no resume, no hub-identity semantics. The command a built-in
/// runs comes from `builtin_command`, not from this table, because `shell`'s
/// program is resolved per-OS at runtime.
pub const BUILTIN_AGENTS: &[(&str, &str)] = &[
    ("claude", "Claude Code"),
    ("codex", "Codex CLI"),
    ("antigravity_cli", "Antigravity CLI"),
    ("gemini", "Gemini CLI"),
    ("shell", "Shell"),
];

/// Presets listed only on a machine that has them (D182). Google moved
/// personal accounts from Gemini CLI to Antigravity CLI in June 2026; it stays
/// a preset for the organizations still on it, because only presets can resume
/// a conversation, but nobody else needs a greyed-out button for it.
const LISTED_WHEN_INSTALLED: &[&str] = &["gemini"];

/// The program a built-in launches. A CLI agent runs a command matching its
/// id, except Antigravity, whose command is `agy`; `shell` (D70) resolves the
/// platform's interactive shell at runtime — the one place in the app that
/// picks a program by operating system.
fn builtin_command(id: &str, search_path: &OsStr) -> String {
    match id {
        "shell" => default_shell(search_path),
        "antigravity_cli" => "agy".to_string(),
        cli => cli.to_string(),
    }
}

/// The interactive shell the built-in `shell` entry launches (D70). Respects
/// the user's environment where a convention for it exists: `$SHELL` on Unix
/// (their login shell, e.g. `/bin/zsh`) when it points to a real program,
/// PowerShell on Windows (`pwsh` if it is installed, else the always-present
/// Windows PowerShell). In every case it falls back to a shell guaranteed to
/// exist so the entry is never dead on arrival. The returned name is fed to
/// `resolve_program` like any other command, so both a bare name (`pwsh`) and
/// an absolute `$SHELL` path resolve correctly.
fn default_shell(search_path: &OsStr) -> String {
    if cfg!(windows) {
        if resolve_program("pwsh", search_path).is_some() {
            "pwsh".to_string()
        } else {
            "powershell".to_string()
        }
    } else {
        // Prefer the login shell, but only when it still resolves: a stale
        // `$SHELL` (login shell removed, or a value leaked in from another
        // machine) must fall back to a shell that exists rather than grey the
        // launch button out. This mirrors the Windows branch's probe of `pwsh`
        // before settling.
        std::env::var("SHELL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && resolve_program(s, search_path).is_some())
            .unwrap_or_else(|| "/bin/sh".to_string())
    }
}

/// Resume-launch args for the built-in agents (B16-B): the flag/subcommand
/// that makes the CLI reattach the most recent conversation in its cwd, from
/// disk, without the original process still running — so a terminal restored
/// read-only after an app restart can become live again (the Resume action).
/// All of them are cwd-scoped, so no session id is needed (Agent NextUp already
/// spawns with cwd = workspace root). `None` = no known resume path (every custom
/// agent, and any unknown id), in which case resuming is simply not offered.
///
/// The forms differ (verified against each CLI's docs, 2026-07; Antigravity
/// 2026-12): most take a flag, but codex takes a `resume` *subcommand* that
/// must come first — which is exactly why a single "append this flag" field
/// would not cover them all (05 D67). These fully replace the (empty) preset
/// args on a resume launch rather than appending, so the subcommand lands in
/// position.
pub fn builtin_resume_args(agent_id: &str) -> Option<Vec<String>> {
    let args: &[&str] = match agent_id {
        "claude" | "antigravity_cli" => &["--continue"],
        "codex" => &["resume", "--last"],
        "gemini" => &["--resume"],
        _ => return None,
    };
    Some(args.iter().map(|s| s.to_string()).collect())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCatalogFile {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub agents: Vec<CustomAgent>,
}

/// One user-defined agent CLI entry as stored on disk.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CustomAgent {
    pub id: String,
    pub title: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Extra environment variables handed to the CLI at launch (D56) — e.g.
    /// `ANTHROPIC_BASE_URL` / `OPENAI_BASE_URL` to point an agent CLI at a
    /// local LLM endpoint without touching the system environment. The PTY
    /// already inherits the app's environment; these override/augment it.
    /// Empty is not written to disk (sorted key order for a stable file).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

/// Catalog entry as surfaced to the GUI and the terminal launcher:
/// preset/custom unified, with the machine-local install probe attached.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentInfo {
    pub id: String,
    pub title: String,
    pub command: String,
    pub args: Vec<String>,
    /// Launch-time env overrides (D56); empty for presets. Always serialized
    /// (unlike the on-disk form) so the GUI editor can round-trip it.
    pub env: BTreeMap<String, String>,
    pub builtin: bool,
    /// Whether `command` resolves on PATH right now (launch menus grey out
    /// uninstalled CLIs instead of failing after a click).
    pub installed: bool,
    /// Whether this agent has a known "resume the last conversation" launch
    /// (B16-B): the built-ins do, custom agents do not. Drives the "Resume"
    /// action offered on a restored or exited terminal tab.
    pub resumable: bool,
}

/// `agents.json` in the app-level directory. The terminal tabs are kept beside
/// it, so this path decides where those live as well.
pub fn default_agent_catalog_path() -> Option<PathBuf> {
    crate::workspace::layout::app_dir().map(|dir| dir.join("agents.json"))
}

pub fn load_catalog(path: &Path) -> Result<AgentCatalogFile> {
    if !path.is_file() {
        return Ok(AgentCatalogFile {
            schema_version: AGENT_CATALOG_SCHEMA_VERSION,
            agents: Vec::new(),
        });
    }
    super::atomic::read_json_file(path)
}

fn save(path: &Path, mut file: AgentCatalogFile) -> Result<()> {
    file.schema_version = AGENT_CATALOG_SCHEMA_VERSION;
    atomic_write_json(path, &file)
}

fn info(
    id: &str,
    title: &str,
    command: &str,
    args: Vec<String>,
    env: BTreeMap<String, String>,
    builtin: bool,
    search_path: &OsStr,
) -> AgentInfo {
    AgentInfo {
        id: id.to_string(),
        title: title.to_string(),
        command: command.to_string(),
        args,
        env,
        builtin,
        installed: resolve_program(command, search_path).is_some(),
        resumable: builtin_resume_args(id).is_some(),
    }
}

/// What the launch menus and Settings show: presets first (stable order), then
/// customs in file order. `installed` is answered against `search_path`, a
/// PATH-formatted directory list.
pub fn list_agents(path: &Path, search_path: &OsStr) -> Result<Vec<AgentInfo>> {
    let mut agents = all_agents(path, search_path)?;
    agents.retain(|a| a.installed || !LISTED_WHEN_INSTALLED.contains(&a.id.as_str()));
    Ok(agents)
}

/// Every entry there is, listed or not.
fn all_agents(path: &Path, search_path: &OsStr) -> Result<Vec<AgentInfo>> {
    let mut agents: Vec<AgentInfo> = BUILTIN_AGENTS
        .iter()
        .map(|(id, title)| {
            let command = builtin_command(id, search_path);
            info(id, title, &command, Vec::new(), BTreeMap::new(), true, search_path)
        })
        .collect();
    for custom in load_catalog(path)?.agents {
        agents.push(info(
            &custom.id,
            &custom.title,
            &custom.command,
            custom.args.clone(),
            custom.env.clone(),
            false,
            search_path,
        ));
    }
    Ok(agents)
}

/// One entry by id. Finds the unlisted ones too: a terminal tab left over from
/// a CLI that has since been removed should say that the CLI is missing, not
/// that nobody has heard of it.
pub fn find_agent(path: &Path, id: &str, search_path: &OsStr) -> Result<AgentInfo> {
    all_agents(path, search_path)?
        .into_iter()
        .find(|a| a.id == id)
        .ok_or_else(|| NextUpError::NotFound(format!("no agent with id {id}")))
}

fn is_builtin_id(id: &str) -> bool {
    BUILTIN_AGENTS.iter().any(|(builtin_id, _)| *builtin_id == id)
}

/// Same character set as custom template ids (D43): these ids end up in
/// session metadata and event payloads, so keep them boring.
fn validate_id(id: &str) -> Result<()> {
    let ok_charset = id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if id.is_empty() || id.len() > 64 || !ok_charset {
        return Err(NextUpError::InvalidInput(format!(
            "agent id must be 1-64 chars of a-z, 0-9 or hyphen, got {id:?}"
        )));
    }
    Ok(())
}

/// Trim and validate env entries (D56): blank-key rows are dropped (like
/// blank args from empty form fields), and a name carrying whitespace, `=`
/// or control chars is rejected — it could never be a real variable and
/// would corrupt the child's environment block. Values keep their content
/// (only surrounding whitespace trimmed); a null byte is refused because it
/// terminates the env block early.
fn sanitize_env(env: BTreeMap<String, String>) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for (key, value) in env {
        let key = key.trim().to_string();
        if key.is_empty() {
            continue;
        }
        if key.contains('=') || key.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(NextUpError::InvalidInput(format!(
                "env var name must have no spaces, '=' or control chars, got {key:?}"
            )));
        }
        if value.contains('\0') {
            return Err(NextUpError::InvalidInput(format!(
                "env value for {key} contains a null byte"
            )));
        }
        out.insert(key, value.trim().to_string());
    }
    Ok(out)
}

/// Insert or update a custom agent. Preset ids are reserved — presets are
/// immutable, and shadowing one would silently change what a launch button
/// does.
pub fn save_custom_agent(path: &Path, agent: CustomAgent) -> Result<()> {
    let agent = CustomAgent {
        id: agent.id.trim().to_string(),
        title: agent.title.trim().to_string(),
        command: agent.command.trim().to_string(),
        args: agent
            .args
            .into_iter()
            .map(|a| a.trim().to_string())
            .filter(|a| !a.is_empty())
            .collect(),
        env: sanitize_env(agent.env)?,
    };
    validate_id(&agent.id)?;
    if is_builtin_id(&agent.id) {
        return Err(NextUpError::InvalidInput(format!(
            "{} is a built-in agent and cannot be overridden",
            agent.id
        )));
    }
    if agent.title.is_empty() {
        return Err(NextUpError::InvalidInput("agent title cannot be empty".into()));
    }
    if agent.command.is_empty() {
        return Err(NextUpError::InvalidInput("agent command cannot be empty".into()));
    }
    let mut file = load_catalog(path)?;
    match file.agents.iter_mut().find(|a| a.id == agent.id) {
        Some(existing) => *existing = agent,
        None => file.agents.push(agent),
    }
    save(path, file)
}

pub fn delete_custom_agent(path: &Path, id: &str) -> Result<()> {
    if is_builtin_id(id) {
        return Err(NextUpError::InvalidInput(format!("built-in agent {id} cannot be removed")));
    }
    let mut file = load_catalog(path)?;
    let before = file.agents.len();
    file.agents.retain(|a| a.id != id);
    if file.agents.len() == before {
        return Err(NextUpError::NotFound(format!("no custom agent with id {id}")));
    }
    save(path, file)
}

/// Locate `name` the way a shell would: walk `search_path` (PATH-formatted)
/// and, on Windows, try the launcher extensions. Returns the first existing
/// file, so `.cmd` npm shims are found even though they later need the cmd.exe
/// host to run. An absolute `name` is checked where it is.
pub fn resolve_program(name: &str, search_path: &OsStr) -> Option<PathBuf> {
    let direct = Path::new(name);
    if direct.is_absolute() {
        return candidate_file(direct, cfg!(windows));
    }
    std::env::split_paths(search_path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .find_map(|dir| candidate_file(&dir.join(name), cfg!(windows)))
}

/// The file `candidate` names, if it is there.
///
/// Windows cannot start a file without an extension, and npm installs one
/// right beside the real launcher (`codex`, a shell script for Git Bash, next
/// to `codex.cmd`). So there the extensions come first, and the bare name only
/// counts when it already carries one. Everywhere else the bare name is the
/// program and an extension means nothing.
fn candidate_file(candidate: &Path, windows: bool) -> Option<PathBuf> {
    if !windows || candidate.extension().is_some() {
        if candidate.is_file() {
            return Some(candidate.to_path_buf());
        }
        if !windows {
            return None;
        }
    }
    ["exe", "cmd", "bat", "com"]
        .iter()
        .map(|ext| candidate.with_extension(ext))
        .find(|with_ext| with_ext.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The test process's own PATH: enough for programs every machine has.
    fn system_path() -> std::ffi::OsString {
        std::env::var_os("PATH").expect("PATH is set where tests run")
    }

    fn catalog_path(dir: &tempfile::TempDir) -> PathBuf {
        dir.path().join("agents.json")
    }

    fn custom(id: &str) -> CustomAgent {
        CustomAgent {
            id: id.into(),
            title: format!("Agent {id}"),
            command: "some-cli".into(),
            args: vec!["--flag".into()],
            env: BTreeMap::new(),
        }
    }

    #[test]
    fn missing_file_lists_exactly_the_presets() {
        let dir = tempfile::tempdir().unwrap();
        let agents = all_agents(&catalog_path(&dir), &system_path()).unwrap();
        assert_eq!(agents.len(), BUILTIN_AGENTS.len());
        assert!(agents.iter().all(|a| a.builtin));
        assert!(agents.iter().all(|a| a.env.is_empty()), "presets carry no env");
        assert_eq!(agents[0].id, "claude");
    }

    /// D182: Gemini CLI is offered only where it is installed, but a tab left
    /// over from it is still recognised after it is gone.
    #[test]
    fn gemini_is_listed_only_where_it_is_installed() {
        let dir = tempfile::tempdir().unwrap();
        let path = catalog_path(&dir);
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let ids = || -> Vec<String> {
            list_agents(&path, bin.as_os_str()).unwrap().into_iter().map(|a| a.id).collect()
        };
        assert_eq!(ids(), ["claude", "codex", "antigravity_cli", "shell"]);
        assert!(find_agent(&path, "gemini", bin.as_os_str()).unwrap().resumable);

        std::fs::write(bin.join(if cfg!(windows) { "gemini.cmd" } else { "gemini" }), "").unwrap();
        assert_eq!(ids(), ["claude", "codex", "antigravity_cli", "gemini", "shell"]);
    }

    /// D182: the command is not the product's name, and a user's own entry for
    /// the same CLI keeps working beside the preset.
    #[test]
    fn antigravity_runs_agy_and_cannot_collide_with_a_custom_entry() {
        let dir = tempfile::tempdir().unwrap();
        let path = catalog_path(&dir);
        assert_eq!(find_agent(&path, "antigravity_cli", &system_path()).unwrap().command, "agy");
        for id in ["antigravity", "agy", "antigravity-cli"] {
            save_custom_agent(&path, custom(id)).unwrap();
            assert!(!find_agent(&path, id, &system_path()).unwrap().builtin);
        }
        let err = save_custom_agent(&path, custom("antigravity_cli")).unwrap_err();
        assert_eq!(err.kind(), "invalid_input");
    }

    /// B16-B: each built-in resumes with its own form — most a flag, codex a
    /// `resume` subcommand that must come first — and unknown/custom ids have
    /// no resume path.
    #[test]
    fn builtin_resume_args_are_per_agent_and_none_for_others() {
        assert_eq!(builtin_resume_args("claude"), Some(vec!["--continue".to_string()]));
        assert_eq!(
            builtin_resume_args("codex"),
            Some(vec!["resume".to_string(), "--last".to_string()]),
            "codex resume is a subcommand, positioned first"
        );
        assert_eq!(builtin_resume_args("antigravity_cli"), Some(vec!["--continue".to_string()]));
        assert_eq!(builtin_resume_args("gemini"), Some(vec!["--resume".to_string()]));
        assert_eq!(builtin_resume_args("mytool"), None, "custom/unknown agents have no resume");
    }

    /// B16-B / D70: `resumable` is computed, so the GUI reads one source of
    /// truth instead of re-listing the built-in ids (which has drifted before,
    /// D63). The CLI presets resume; the built-in `shell` (a plain
    /// terminal, no conversation to reattach) and every custom agent do not —
    /// so "built-in" alone no longer implies "resumable".
    #[test]
    fn cli_presets_resume_shell_and_customs_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let path = catalog_path(&dir);
        save_custom_agent(&path, custom("mytool")).unwrap();
        let agents = all_agents(&path, &system_path()).unwrap();
        for id in ["claude", "codex", "antigravity_cli", "gemini"] {
            assert!(
                agents.iter().find(|a| a.id == id).unwrap().resumable,
                "CLI preset {id} is resumable"
            );
        }
        assert!(
            !agents.iter().find(|a| a.id == "shell").unwrap().resumable,
            "the built-in shell has no conversation to resume"
        );
        assert!(
            !agents.iter().find(|a| a.id == "mytool").unwrap().resumable,
            "a custom agent is not resumable"
        );
    }

    /// D70: the built-in shell is always listed, is a plain terminal (not
    /// resumable), and resolves to a real program on this machine so its
    /// launch button is never greyed out. Its command is filled in per-OS at
    /// read time rather than stored in `BUILTIN_AGENTS`.
    #[test]
    fn builtin_shell_is_present_installed_and_not_resumable() {
        let dir = tempfile::tempdir().unwrap();
        let shell = list_agents(&catalog_path(&dir), &system_path())
            .unwrap()
            .into_iter()
            .find(|a| a.id == "shell")
            .expect("shell is a built-in");
        assert!(shell.builtin);
        assert!(!shell.resumable, "a shell has no conversation to resume");
        assert!(!shell.command.is_empty(), "command is resolved per-OS, not blank");
        assert!(shell.installed, "the resolved default shell must exist on this machine");
    }

    #[test]
    fn custom_env_roundtrips_trimmed_and_empty_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = catalog_path(&dir);

        // No env → the on-disk file must not carry an "env" key at all.
        save_custom_agent(&path, custom("plain")).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("\"env\""), "empty env must not be serialized, got: {raw}");
        assert!(find_agent(&path, "plain", &system_path()).unwrap().env.is_empty());

        // With env → survives the roundtrip, trimmed; blank-key rows dropped.
        let mut withenv = custom("local-claude");
        withenv.env = BTreeMap::from([
            ("ANTHROPIC_BASE_URL".to_string(), "  http://localhost:8080 ".to_string()),
            ("   ".to_string(), "orphan".to_string()),
        ]);
        save_custom_agent(&path, withenv).unwrap();
        let got = find_agent(&path, "local-claude", &system_path()).unwrap();
        assert_eq!(got.env.len(), 1, "blank-key row is dropped");
        assert_eq!(got.env.get("ANTHROPIC_BASE_URL").unwrap(), "http://localhost:8080");
    }

    #[test]
    fn invalid_env_names_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = catalog_path(&dir);
        for bad in ["HAS SPACE", "HAS=EQ", "tab\tname"] {
            let mut agent = custom("ok");
            agent.env = BTreeMap::from([(bad.to_string(), "v".to_string())]);
            assert_eq!(
                save_custom_agent(&path, agent).unwrap_err().kind(),
                "invalid_input",
                "should reject env name {bad:?}"
            );
        }
    }

    #[test]
    fn custom_agent_roundtrip_upsert_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let path = catalog_path(&dir);
        save_custom_agent(&path, custom("my-cli")).unwrap();

        let agents = all_agents(&path, &system_path()).unwrap();
        assert_eq!(agents.len(), BUILTIN_AGENTS.len() + 1);
        let mine = agents.iter().find(|a| a.id == "my-cli").unwrap();
        assert!(!mine.builtin);
        assert_eq!(mine.args, vec!["--flag".to_string()]);

        // Upsert edits in place — no duplicate entry.
        let mut edited = custom("my-cli");
        edited.title = "Renamed".into();
        save_custom_agent(&path, edited).unwrap();
        let agents = all_agents(&path, &system_path()).unwrap();
        assert_eq!(agents.len(), BUILTIN_AGENTS.len() + 1);
        assert_eq!(find_agent(&path, "my-cli", &system_path()).unwrap().title, "Renamed");

        delete_custom_agent(&path, "my-cli").unwrap();
        assert_eq!(all_agents(&path, &system_path()).unwrap().len(), BUILTIN_AGENTS.len());
        assert_eq!(delete_custom_agent(&path, "my-cli").unwrap_err().kind(), "not_found");
    }

    #[test]
    fn presets_cannot_be_shadowed_or_removed() {
        let dir = tempfile::tempdir().unwrap();
        let path = catalog_path(&dir);
        let err = save_custom_agent(&path, custom("claude")).unwrap_err();
        assert_eq!(err.kind(), "invalid_input");
        let err = delete_custom_agent(&path, "claude").unwrap_err();
        assert_eq!(err.kind(), "invalid_input");
    }

    #[test]
    fn ids_and_fields_are_validated() {
        let dir = tempfile::tempdir().unwrap();
        let path = catalog_path(&dir);
        for bad_id in ["", "Has Space", "UPPER", "läuft", &"x".repeat(65)] {
            let mut agent = custom("ok");
            agent.id = bad_id.to_string();
            assert_eq!(save_custom_agent(&path, agent).unwrap_err().kind(), "invalid_input");
        }
        let mut untitled = custom("ok");
        untitled.title = "  ".into();
        assert_eq!(save_custom_agent(&path, untitled).unwrap_err().kind(), "invalid_input");
        let mut no_command = custom("ok");
        no_command.command = "".into();
        assert_eq!(save_custom_agent(&path, no_command).unwrap_err().kind(), "invalid_input");
        // Blank arg entries (empty form fields) are dropped, not stored.
        let mut gappy = custom("ok");
        gappy.args = vec!["  ".into(), "--real".into()];
        save_custom_agent(&path, gappy).unwrap();
        assert_eq!(find_agent(&path, "ok", &system_path()).unwrap().args, vec!["--real".to_string()]);
    }

    #[test]
    fn install_probe_reflects_path_reality() {
        let dir = tempfile::tempdir().unwrap();
        let path = catalog_path(&dir);
        let mut real = custom("real-cli");
        // A command that exists on every supported platform's PATH.
        real.command = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
        save_custom_agent(&path, real).unwrap();
        let mut ghost = custom("ghost-cli");
        ghost.command = "definitely-not-a-real-command-nextup".into();
        save_custom_agent(&path, ghost).unwrap();

        let agents = list_agents(&path, &system_path()).unwrap();
        assert!(agents.iter().find(|a| a.id == "real-cli").unwrap().installed);
        assert!(!agents.iter().find(|a| a.id == "ghost-cli").unwrap().installed);
    }

    /// The bug behind D181: the answer must come from the PATH handed in, so
    /// a CLI installed after the app started is found on the next look, and
    /// one the app's own PATH never listed is found at all.
    #[test]
    fn install_probe_follows_the_path_it_is_given() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let claude = |search: &OsStr| {
            find_agent(&catalog_path(&dir), "claude", search).unwrap().installed
        };
        assert!(!claude(bin.as_os_str()), "nothing is installed there yet");

        let file = bin.join(if cfg!(windows) { "claude.exe" } else { "claude" });
        std::fs::write(&file, "").unwrap();
        assert!(claude(bin.as_os_str()), "installed since, and seen without a restart");
        assert!(!claude(OsStr::new("")), "only the given PATH counts");
        assert_eq!(resolve_program("claude", bin.as_os_str()), Some(file));
    }

    /// npm puts `codex` (a shell script) and `codex.cmd` side by side. Windows
    /// can only start the second; everywhere else the first is the program.
    #[test]
    fn windows_prefers_a_launcher_over_an_extensionless_script() {
        let dir = tempfile::tempdir().unwrap();
        let bare = dir.path().join("codex");
        std::fs::write(&bare, "").unwrap();
        assert_eq!(candidate_file(&bare, false), Some(bare.clone()));
        assert_eq!(candidate_file(&bare, true), None, "Windows cannot start it");

        let shim = dir.path().join("codex.cmd");
        std::fs::write(&shim, "").unwrap();
        assert_eq!(candidate_file(&bare, true), Some(shim.clone()));
        assert_eq!(candidate_file(&shim, true), Some(shim), "a full name is taken as is");
        assert_eq!(candidate_file(&bare, false), Some(bare), "Unix ignores extensions");
    }
}
