use super::*;

#[test]
fn unreadable_config_disables_writes_for_the_whole_session() {
    let mut settings = Settings::unsaved_defaults();
    settings.collapsed = true;
    let path = std::env::temp_dir().join(format!("WeDock-invalid-{}.json", std::process::id()));
    let mut sentinel = fs::File::create_new(&path).unwrap();
    std::io::Write::write_all(&mut sentinel, b"{bad").unwrap();
    drop(sentinel);
    let outcome = settings.save_to(&path);
    let bytes = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    assert!(outcome.is_err());
    assert_eq!(bytes, b"{bad");
    assert!(!serde_json::to_string(&settings)
        .unwrap()
        .contains("write_blocked"));
}

#[test]
fn remember_retains_hidden_profiles_but_rejects_reused_pids() {
    let mut settings = Settings::default();
    let mut active = test_client(1);
    active.key = "10-000000000000000a".into();
    let mut hidden = test_client(2);
    hidden.key = "20-000000000000000b".into();
    let stale = "20-000000000000000a".to_owned();
    for key in [&hidden.key, &stale] {
        settings.order.push((key.clone(), "生活".into()));
        settings.profiles.insert(
            key.clone(),
            AccountProfile {
                tone: Some(3),
                mode: Some(BadgeMode::Local),
                avatar_path: Some("portrait.png".into()),
                ..Default::default()
            },
        );
    }
    settings.remember_with(&[active], |pid| (pid == 20).then_some(11));
    assert_eq!(settings.note_for(&hidden).as_deref(), Some("生活"));
    let profile = settings.profile_for(&hidden).unwrap();
    assert_eq!(profile.tone, Some(3));
    assert_eq!(profile.avatar_path.as_deref(), Some("portrait.png"));
    assert_eq!(profile.resolved_mode(), BadgeMode::Local);
    assert!(!settings.profiles.contains_key(&stale));
    assert!(!settings.order.iter().any(|(k, _)| k == &stale));
}

#[test]
fn legacy_profile_survives_a_save_and_rekey() {
    let mut s = Settings::default();
    let mut c = test_client(1);
    c.key = "10-000000000000000a".into();
    let key = format!("{}-0x123", c.key);
    s.profiles.insert(
        key.clone(),
        AccountProfile {
            tone: Some(3),
            ..Default::default()
        },
    );
    assert_eq!(s.profile_for(&c).and_then(|p| p.tone), Some(3));
    s.remember_with(std::slice::from_ref(&c), |_| None);
    assert_eq!(s.profiles[&c.key].tone, Some(3));
    assert!(!s.profiles.contains_key(&key));
}

#[test]
fn failed_atomic_save_preserves_previous_json_and_removes_temp() {
    use std::os::windows::fs::OpenOptionsExt;
    let path = std::env::temp_dir().join(format!("wedock-locked-{}.json", std::process::id()));
    let lock = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    let settings = Settings::default();
    assert!(settings.save_to(&path).is_err());
    assert!(!path.with_extension("json.tmp").exists());
    drop(lock);
    assert!(fs::read(&path).unwrap().is_empty());
    settings.save_to(&path).unwrap();
    let _: Settings = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    fs::remove_file(path).unwrap();
}

#[test]
fn process_keys_only_match_a_live_process_with_the_same_start_time() {
    for key in ["", "0-0000000000000000", "20-aa", "20-000000000000000z"] {
        assert!(!live_process_key(key, &|_| panic!("invalid key queried")));
    }
    let legacy = "20-000000000000000b-0x123";
    assert!(live_process_key(legacy, &|pid| (pid == 20).then_some(11)));
    assert!(!live_process_key(legacy, &|_| None));
    assert!(!live_process_key(legacy, &|_| Some(12)));
}

#[test]
fn file_dialog_cancel_does_not_report_a_successful_launch() {
    assert!(!dialog_failure(0).unwrap());
    assert!(dialog_failure(1).is_err());
}
