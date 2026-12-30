//! `NEXTUP_APP_DIR` has to move the whole app-level store (D183).
//!
//! Three of its files used to resolve against the home directory on their own,
//! so a scratch copy of the app showed the developer's real terminal tabs, and
//! closing them there deleted the records the installed app restores from.
//!
//! This lives in its own test binary because the variable is process-global:
//! set from a unit test it would leak into the tests running beside it. Keep
//! it to one test for the same reason.

use std::path::PathBuf;

use nextup_core::workspace::{agent_catalog, layout, registry, teams, templates};

#[test]
fn every_app_level_file_follows_the_override() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::env::set_var("NEXTUP_APP_DIR", dir.path());

    let resolved: [(&str, Option<PathBuf>); 4] = [
        ("registry.json", registry::default_registry_path()),
        ("teams.json", teams::default_teams_path()),
        // terminals/ is derived from this one: it sits beside agents.json.
        ("agents.json", agent_catalog::default_agent_catalog_path()),
        ("templates", templates::default_custom_dir()),
    ];
    for (name, path) in resolved {
        assert_eq!(path, Some(dir.path().join(name)), "{name} ignored NEXTUP_APP_DIR");
    }

    // Empty means unset, not "the current directory".
    std::env::set_var("NEXTUP_APP_DIR", "");
    let home = layout::app_dir().expect("home");
    assert!(home.is_absolute() && home.ends_with(".nextup"), "got {home:?}");
}
