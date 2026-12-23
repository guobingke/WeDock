//! WeChat exposes a display name, not a stable account identifier.
use crate::{
    client::{Avatar, Client},
    desktop::{AccountProfile, BadgeMode},
    Settings,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const REFRESH: Duration = Duration::from_secs(120);

pub fn recheck(c: &mut Client, now: Instant) {
    c.next_name_at = Some(now);
    c.avatar_probe_at = Some(now);
    c.account_probes = 0;
}

pub fn edit(c: &mut Client, settings: &mut Settings) -> bool {
    c.edited = true;
    if c.account.is_none() || c.ambiguous {
        return false;
    }
    settings.set_note(c, &c.note);
    settings.set_profile(
        c,
        AccountProfile {
            tone: c.tone,
            show_name: c.badge_mode == BadgeMode::Initial,
            mode: Some(c.badge_mode),
            avatar_path: c.avatar_path.clone(),
        },
    );
    true
}

fn clear_preferences(c: &mut Client) {
    c.note.clear();
    c.tone = None;
    c.avatar_path = None;
    c.badge_mode = BadgeMode::Account;
}

fn bind(clients: &mut [Client], i: usize, settings: &mut Settings, account: String) -> bool {
    let mut duplicate = false;
    for (j, other) in clients.iter_mut().enumerate() {
        if i != j && other.account.as_ref() == Some(&account) {
            // Once ambiguous, keep each binding window-local until the identity changes.
            duplicate = true;
            other.ambiguous = true;
            if !other.edited {
                clear_preferences(other);
            }
        }
    }
    let c = &mut clients[i];
    if c.account_avatar.take().is_some() || c.account.is_some() {
        c.avatar_probe_at = None;
    }
    if c.account.is_some() {
        c.edited = false;
        clear_preferences(c);
    }
    c.account = Some(account);
    c.ambiguous = duplicate;
    if c.edited {
        return edit(c, settings);
    }
    if duplicate {
        clear_preferences(c);
        return false;
    }
    if let Some(prof) = settings.profile_for(c) {
        c.tone = prof.tone;
        c.badge_mode = prof.resolved_mode();
        c.avatar_path = prof.avatar_path;
    }
    if let Some(note) = settings.note_for(c) {
        c.note = note;
    }
    false
}

#[derive(Default)]
pub struct Change {
    pub identity: bool,
    pub avatar: bool,
    pub save: bool,
}

pub fn apply(
    clients: &mut [Client],
    i: usize,
    settings: &mut Settings,
    name: Option<String>,
    avatar: Option<Avatar>,
    now: Instant,
) -> Change {
    let mut change = Change::default();
    if let Some(account) = name {
        if clients[i].account.as_ref() != Some(&account) {
            change.identity = true;
            change.save = bind(clients, i, settings, account);
        }
        clients[i].next_name_at = Some(now + REFRESH);
    } else if clients[i].account.is_some() {
        // Never replace a known person's portrait with an unidentified sample.
        return change;
    }
    let c = &mut clients[i];
    if let Some(image) = avatar {
        c.avatar_probe_at = Some(now + REFRESH);
        if c.account_avatar.as_deref() != Some(&image) {
            c.account_avatar = Some(Arc::new(image));
            change.avatar = true;
        }
    }
    if c.account.is_some() && (c.account_avatar.is_some() || c.badge_mode != BadgeMode::Account) {
        c.account_probes = 0;
    }
    change
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{desktop::BadgeMode, profile_due, test_client, Settings};
    use std::time::Instant;

    fn identify(cs: &mut [crate::Client], i: usize, name: &str, settings: &mut Settings) {
        apply(
            cs,
            i,
            settings,
            Some(format!("wechat:account:{name}")),
            None,
            Instant::now(),
        );
    }

    #[test]
    fn avatar_must_not_cross_an_identity_boundary() {
        let mut cs = [test_client(1)];
        let mut s = Settings::default();
        let now = Instant::now();
        let avatar = || {
            let buf: Vec<u8> = (0..40 * 40 * 4).map(|v| v as u8).collect();
            crate::client::extract_avatar(&buf, 40, 40, 0, 0, 40, 40, crate::Kind::WeChat).unwrap()
        };
        assert!(apply(&mut cs, 0, &mut s, None, Some(avatar()), now).avatar);
        identify(&mut cs, 0, "B", &mut s);
        assert!(cs[0].account_avatar.is_none());
        assert!(profile_due(&cs[0], now, true));
        assert!(!apply(&mut cs, 0, &mut s, None, Some(avatar()), now).avatar);
        let name = cs[0].account.clone();
        assert!(apply(&mut cs, 0, &mut s, name.clone(), Some(avatar()), now).avatar);
        let row = crate::ui::ItemView::from(&cs[0]);
        assert_eq!(row.name, "B");
        assert!(!apply(&mut cs, 0, &mut s, name, Some(avatar()), now).avatar);
        assert!(Arc::ptr_eq(
            row.account_avatar.as_ref().unwrap(),
            cs[0].account_avatar.as_ref().unwrap()
        ));
        recheck(&mut cs[0], now);
        assert!(profile_due(&cs[0], now, true));
        identify(&mut cs, 0, "C", &mut s);
        assert!(cs[0].account_avatar.is_none());
    }

    #[test]
    fn duplicate_names_do_not_share_preferences() {
        let mut cs = [test_client(1), test_client(2)];
        let mut s = Settings::default();
        s.notes.insert("wechat:account:A".into(), "历史".into());
        identify(&mut cs, 0, "A", &mut s);
        assert_eq!(cs[0].name(), "历史");
        identify(&mut cs, 1, "A", &mut s);
        assert_eq!(cs[0].name(), "A");
        assert_eq!(cs[1].name(), "A");
        cs[0].note = "临时".into();
        edit(&mut cs[0], &mut s);
        s.remember(&cs);
        assert_eq!(s.notes["wechat:account:A"], "历史");
        assert_eq!(cs[1].name(), "A");
        assert!(s.profiles.is_empty());
    }

    #[test]
    fn prefer_local_edits_until_relogin() {
        let mut cs = [test_client(1)];
        let mut s = Settings::default();
        cs[0].tone = Some(3);
        cs[0].badge_mode = BadgeMode::Local;
        cs[0].avatar_path = Some("local.png".into());
        cs[0].note = "自定义".into();
        assert!(!edit(&mut cs[0], &mut s));
        identify(&mut cs, 0, "A", &mut s);
        assert_eq!(s.profiles["wechat:account:A"].tone, Some(3));
        assert_eq!(cs[0].name(), "自定义");
        let now = Instant::now();
        assert!(!profile_due(&cs[0], now, true));
        recheck(&mut cs[0], now);
        assert!(profile_due(&cs[0], now, true));
        identify(&mut cs, 0, "B", &mut s);
        assert_eq!(cs[0].name(), "B");
        assert_eq!(cs[0].badge_mode, BadgeMode::Account);
        assert!(cs[0].avatar_path.is_none());
        identify(&mut cs, 0, "A", &mut s);
        assert_eq!(cs[0].name(), "自定义");
        assert_eq!(cs[0].avatar_path.as_deref(), Some("local.png"));
    }
}
