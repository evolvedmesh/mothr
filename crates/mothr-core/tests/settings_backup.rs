//! Reading a `settings.toml` that has something this version can't use keeps what it can, keeps a
//! copy of the file, and says so. Runs against a throwaway `MOTHR_HOME`, so it is the only test in
//! this file.

use mothr_core::config::{Settings, settings_path};
use mothr_core::{AgentKind, PermissionMode, ThemePreference};

fn backups() -> Vec<std::path::PathBuf> {
    let dir = settings_path().parent().unwrap().to_path_buf();
    let mut found: Vec<_> = std::fs::read_dir(dir).unwrap().filter_map(|e| Some(e.ok()?.path())).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("settings.toml.bak-"))).collect();
    found.sort();
    found
}

#[test]
fn a_file_with_something_unusable_is_kept_and_reported() {
    let home = tempfile::tempdir().unwrap();
    // SAFETY: this test binary runs this one test, so nothing else reads the environment.
    unsafe { std::env::set_var("MOTHR_HOME", home.path()) };
    std::fs::create_dir_all(settings_path().parent().unwrap()).unwrap();

    // Nothing on disk: the defaults, and nothing to say.
    let (_, issue) = Settings::load_checked();
    assert!(issue.is_none());

    // A good file is read as it is.
    std::fs::write(settings_path(), "theme = \"light\"\n[last_modes]\nclaude_code = \"plan\"\n").unwrap();
    let (settings, issue) = Settings::load_checked();
    assert!(issue.is_none() && backups().is_empty());
    assert_eq!(settings.theme, ThemePreference::Light);

    // An agent this version doesn't know in a map: the rest of the file is used.
    let text = "theme = \"light\"\nremember_permission_mode = true\n[last_modes]\nopencode = \"plan\"\nclaude_code = \"plan\"\n";
    std::fs::write(settings_path(), text).unwrap();
    let (settings, issue) = Settings::load_checked();
    assert_eq!(settings.theme, ThemePreference::Light);
    assert!(settings.remember_permission_mode);
    assert_eq!(settings.last_modes.get(&AgentKind::ClaudeCode), Some(&PermissionMode::Plan));
    assert_eq!(settings.last_modes.len(), 1);
    let issue = issue.expect("the skipped entry is reported");
    assert_eq!(issue.dropped, ["last_modes.opencode"]);
    let kept = backups();
    assert_eq!(kept.len(), 1);
    assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), text, "the copy is the file as it was");
    assert_eq!(issue.backup.as_ref(), Some(&kept[0]));
    assert!(issue.message().contains("settings.toml.bak-") && issue.message().contains("last_modes.opencode"), "{}", issue.message());
    assert_eq!(std::fs::read_to_string(settings_path()).unwrap(), text, "reading never rewrites the file");

    // A value of the wrong kind: only that key goes back to its default.
    std::fs::write(settings_path(), "theme = \"purple\"\nui_scale = 1.3\n").unwrap();
    let (settings, issue) = Settings::load_checked();
    assert_eq!(settings.theme, Settings::default().theme);
    assert_eq!(settings.ui_scale, 1.3);
    assert_eq!(issue.unwrap().dropped, ["theme"]);

    // Not TOML at all: the defaults, and the file is kept.
    let broken = "theme = \n[[";
    std::fs::write(settings_path(), broken).unwrap();
    let (settings, issue) = Settings::load_checked();
    assert_eq!(settings.ui_scale, Settings::default().ui_scale);
    let issue = issue.unwrap();
    assert!(issue.dropped[0].starts_with("the whole file"), "{:?}", issue.dropped);
    assert!(issue.backup.as_ref().is_some_and(|b| std::fs::read_to_string(b).unwrap() == broken));
}
