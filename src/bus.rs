use std::{collections::{HashMap, VecDeque}, process::{Child, Command}, sync::{Arc, Condvar, Mutex}, time::Duration};
use zbus::zvariant::OwnedValue;

const PATH: &str = "/org/freedesktop/Notifications";
const INTERFACE: &str = "org.freedesktop.Notifications";

// The desktop notification protocol permits an empty label on the default action.
// Keep the original key for ActionInvoked and only change the displayed text.
fn action_label(key: &str, label: &str) -> String {
    if !label.trim().is_empty() {
        label.to_owned()
    } else if key == "default" {
        "打开".into()
    } else {
        "操作".into()
    }
}

struct Notice {
    id: u32,
    app: String,
    title: String,
    body: String,
    actions: Vec<String>,
    timeout: i32,
    mood: String,
}

#[derive(Default)]
struct State {
    next: u32,
    queue: VecDeque<Notice>,
    active: Option<(Notice, Child)>,
}

struct Notifications(Arc<(Mutex<State>, Condvar)>);

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Notifications {
    fn get_capabilities(&self) -> Vec<&str> { vec!["body", "actions"] }

    fn get_server_information(&self) -> (&str, &str, &str, &str) {
        ("Anima", "Anima", "0.1.0", "1.2")
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(&self, app_name: String, replaces_id: u32, app_icon: String, summary: String, body: String, actions: Vec<String>, hints: HashMap<String, OwnedValue>, expire_timeout: i32) -> u32 {
        let _ = app_icon;
        if let Err(error) = crate::memory::append_notification(&app_name, &summary, &body) {
            eprintln!("Anima notification history: {error}");
        }
        let mut state = self.0.0.lock().unwrap();
        let existing = replaces_id != 0 && (state.queue.iter().any(|n| n.id == replaces_id) || state.active.as_ref().is_some_and(|(n, _)| n.id == replaces_id));
        let id = if existing { replaces_id } else { state.next = state.next.wrapping_add(1).max(1); state.next };
        state.queue.retain(|n| n.id != id);
        if state.active.as_ref().is_some_and(|(n, _)| n.id == id) {
            if let Some((_, mut child)) = state.active.take() { let _ = child.kill(); let _ = child.wait(); }
        }
        let urgency = hints.get("urgency").and_then(|v| u8::try_from(v).ok()).unwrap_or(1);
        let mood = if urgency == 2 { "alert" } else { "calm" };
        state.queue.push_back(Notice { id, app: app_name, title: summary, body, actions, timeout: expire_timeout, mood: mood.into() });
        self.0.1.notify_one();
        id
    }

    async fn close_notification(&self, id: u32, #[zbus(connection)] conn: &zbus::Connection) -> zbus::fdo::Result<()> {
        let removed = {
            let mut state = self.0.0.lock().unwrap();
            let before = state.queue.len();
            state.queue.retain(|n| n.id != id);
            let mut removed = before != state.queue.len();
            if state.active.as_ref().is_some_and(|(n, _)| n.id == id) {
                if let Some((_, mut child)) = state.active.take() { let _ = child.kill(); let _ = child.wait(); }
                removed = true;
            }
            removed
        };
        if removed { conn.emit_signal(None::<&str>, PATH, INTERFACE, "NotificationClosed", &(id, 3u32)).await.map_err(|e| zbus::fdo::Error::Failed(e.to_string()))?; }
        Ok(())
    }

    #[zbus(signal)]
    async fn notification_closed(emitter: &zbus::object_server::SignalEmitter<'_>, id: u32, reason: u32) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn action_invoked(emitter: &zbus::object_server::SignalEmitter<'_>, id: u32, action_key: &str) -> zbus::Result<()>;
}

pub(crate) fn history_lock() -> std::io::Result<std::fs::File> {
    std::fs::File::options().write(true).create(true).truncate(false)
        .open(crate::monitor::state_dir()?.join("notification-server.lock"))
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let state = Arc::new((Mutex::new(State::default()), Condvar::new()));
    let conn = zbus::blocking::connection::Builder::session()?.serve_at(PATH, Notifications(state.clone()))?.name(INTERFACE)?.build()?;
    // The passive monitor only records notifications handled by other servers.
    let _history_lock = history_lock().and_then(|file| {
        file.lock()?;
        Ok(file)
    }).inspect_err(|error| eprintln!("Anima history lock: {error}"));
    loop {
        let mut guard = state.0.lock().unwrap();
        while guard.active.is_none() && guard.queue.is_empty() {
            guard = state.1.wait(guard).unwrap();
        }
        let mut state = guard;
        if let Some((notice, child)) = state.active.as_mut() {
            if let Some(status) = child.try_wait()? {
                let code = status.code().unwrap_or(2);
                if code >= 10 {
                    if let Some(key) = notice.actions.get(((code - 10) * 2) as usize) {
                        conn.emit_signal(None::<&str>, PATH, INTERFACE, "ActionInvoked", &(notice.id, key))?;
                    }
                }
                conn.emit_signal(None::<&str>, PATH, INTERFACE, "NotificationClosed", &(notice.id, if code == 0 { 1u32 } else { 2u32 }))?;
                state.active = None;
            }
        }
        if state.active.is_none() {
            if let Some(notice) = state.queue.pop_front() {
                let timeout = if notice.timeout < 0 { 8000 } else { notice.timeout };
                let mut command = Command::new(std::env::current_exe()?);
                command.env("ANIMA_HISTORY_RECORDED", "1").args(["popup", &notice.mood, &notice.title, &notice.body, &notice.app, &timeout.to_string()]);
                command.args(notice.actions.chunks_exact(2).take(4).map(|pair| action_label(&pair[0], &pair[1])));
                match command.spawn() {
                    Ok(child) => state.active = Some((notice, child)),
                    Err(error) => { eprintln!("{error}"); conn.emit_signal(None::<&str>, PATH, INTERFACE, "NotificationClosed", &(notice.id, 4u32))?; }
                }
            }
        }
        drop(state);
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::action_label;

    #[test]
    fn notification_actions_have_visible_labels() {
        assert_eq!(action_label("default", ""), "打开");
        assert_eq!(action_label("reply", "  "), "操作");
        assert_eq!(action_label("default", "查看详情"), "查看详情");
    }
}
