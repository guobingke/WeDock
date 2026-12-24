//! Only attached processes can wake the host for focus, geometry and title
//! events. The host UI thread owns and drops these hooks.
use super::*;

const EVENTS: [u32; 11] = [
    EVENT_SYSTEM_CAPTURESTART,
    EVENT_SYSTEM_CAPTUREEND,
    EVENT_OBJECT_FOCUS,
    EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND,
    EVENT_SYSTEM_MINIMIZESTART,
    EVENT_SYSTEM_MOVESIZESTART,
    EVENT_OBJECT_LOCATIONCHANGE,
    EVENT_OBJECT_NAMECHANGE,
    EVENT_OBJECT_HIDE,
    EVENT_OBJECT_SHOW,
];

struct ProcessHooks([HWINEVENTHOOK; EVENTS.len()]);

impl Drop for ProcessHooks {
    fn drop(&mut self) {
        for hook in self.0 {
            if !hook.is_null() {
                unsafe { UnhookWinEvent(hook) };
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct EventHooks(HashMap<(u32, u64), ProcessHooks>);

impl EventHooks {
    pub(crate) unsafe fn sync(&mut self, clients: &[Client]) {
        let attached = clients
            .iter()
            .filter(|c| c.embedded.is_some() && c.pid != 0)
            .map(|c| (c.pid, c.start_time));
        self.0.retain(|key, _| attached.clone().any(|k| k == *key));
        for key in attached {
            self.0.entry(key).or_insert_with(|| {
                ProcessHooks(EVENTS.map(|event| {
                    SetWinEventHook(
                        event,
                        event,
                        null_mut(),
                        Some(client_win_event),
                        key.0,
                        0,
                        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                    )
                }))
            });
        }
    }
}

#[test]
fn no_global_event_hook_for_undocked_processes() {
    let mut hooks = EventHooks::default();
    let mut client = crate::test_client(1);
    client.pid = std::process::id();
    unsafe { hooks.sync(&[client]) };
    assert!(hooks.0.is_empty());
}
