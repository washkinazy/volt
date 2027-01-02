use serde::Deserialize;
use std::{
    cell::OnceCell,
    collections::VecDeque,
    rc::Rc,
    time::{Duration, Instant},
};

const MAX_ACTIVE: usize = 128;
const ACTION_CLOSE_GRACE: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Urgency {
    Low,
    #[default]
    Normal,
    Critical,
}

impl Urgency {
    fn default_timeout(self) -> Duration {
        Duration::from_secs(match self {
            Self::Low | Self::Critical => 2,
            Self::Normal => 6,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Action {
    pub(crate) key: String,
    pub(crate) label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Image {
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) stride: usize,
    pub(crate) has_alpha: bool,
    pub(crate) bytes: Vec<u8>,
}

#[derive(Clone, Debug)]
pub(crate) struct Request {
    pub(crate) sender: String,
    pub(crate) replaces_id: u32,
    pub(crate) app_name: String,
    pub(crate) app_icon: Option<String>,
    pub(crate) desktop_entry: Option<String>,
    pub(crate) category: Option<String>,
    pub(crate) urgency: Urgency,
    pub(crate) summary: String,
    pub(crate) body: String,
    pub(crate) actions: Vec<Action>,
    pub(crate) image: Option<Image>,
    pub(crate) progress: Option<u8>,
    pub(crate) timeout_ms: i32,
    pub(crate) transient: bool,
    pub(crate) resident: bool,
}

impl Default for Request {
    fn default() -> Self {
        Self {
            sender: String::new(),
            replaces_id: 0,
            app_name: String::new(),
            app_icon: None,
            desktop_entry: None,
            category: None,
            urgency: Urgency::Normal,
            summary: String::new(),
            body: String::new(),
            actions: Vec::new(),
            image: None,
            progress: None,
            timeout_ms: -1,
            transient: false,
            resident: false,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub(crate) id: u32,
    pub(crate) notification: Rc<Request>,
    pub(crate) verified_desktop_id: Rc<OnceCell<String>>,
    pub(crate) group: Option<String>,
    live: bool,
}

impl Entry {
    pub(crate) fn can_invoke_actions(&self) -> bool {
        self.live
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum CloseReason {
    Expired = 1,
    Dismissed = 2,
    ClosedByCall = 3,
    Undefined = 4,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Event {
    Closed {
        sender: String,
        id: u32,
        reason: CloseReason,
    },
    ActionInvoked {
        sender: String,
        id: u32,
        key: String,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Visibility {
    #[default]
    Popup,
    HistoryOnly,
    Hidden,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Rule {
    pub(crate) app: Option<String>,
    pub(crate) category: Option<String>,
    pub(crate) urgency: Option<Urgency>,
    pub(crate) timeout_ms: Option<u64>,
    pub(crate) visibility: Option<Visibility>,
    pub(crate) group: Option<bool>,
}

impl Rule {
    fn matches(&self, request: &Request) -> bool {
        self.app.as_ref().is_none_or(|app| {
            request.app_name.eq_ignore_ascii_case(app)
                || request
                    .desktop_entry
                    .as_ref()
                    .is_some_and(|entry| entry.eq_ignore_ascii_case(app))
        }) && self
            .category
            .as_ref()
            .is_none_or(|category| request.category.as_ref() == Some(category))
            && self
                .urgency
                .is_none_or(|urgency| urgency == request.urgency)
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    pub(crate) max_visible: usize,
    pub(crate) history_limit: usize,
    pub(crate) rules: Vec<Rule>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_visible: 4,
            history_limit: 50,
            rules: Vec::new(),
        }
    }
}

impl Settings {
    pub(crate) fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            (1..=4).contains(&self.max_visible),
            "max_visible must be between 1 and 4"
        );
        anyhow::ensure!(
            self.history_limit <= 100,
            "history_limit must be at most 100"
        );
        anyhow::ensure!(self.rules.len() <= 100, "at most 100 rules are supported");
        anyhow::ensure!(
            self.rules
                .iter()
                .all(|rule| rule.timeout_ms.is_none_or(|ms| ms <= 86_400_000)),
            "rule timeouts must be at most 24 hours in milliseconds"
        );
        Ok(())
    }

    fn policy(&self, request: &Request) -> Policy {
        let mut rule_timeout = None;
        let mut visibility = Visibility::Popup;
        let mut group = true;
        for rule in self.rules.iter().filter(|rule| rule.matches(request)) {
            rule_timeout = rule.timeout_ms.or(rule_timeout);
            visibility = rule.visibility.unwrap_or(visibility);
            group = rule.group.unwrap_or(group);
        }
        let sender_timeout = (request.urgency != Urgency::Critical)
            .then(|| u64::try_from(request.timeout_ms).ok())
            .flatten();
        let timeout = match rule_timeout.or(sender_timeout) {
            None => Some(request.urgency.default_timeout()),
            Some(0) => None,
            Some(ms) => Some(Duration::from_millis(ms)),
        };
        Policy {
            timeout,
            visibility,
            group,
        }
    }
}

struct Policy {
    timeout: Option<Duration>,
    visibility: Visibility,
    group: bool,
}

struct Pending {
    entry: Entry,
    deadline: Option<Instant>,
    popup: bool,
    dismiss_after_action: bool,
}

impl Pending {
    fn close(&self, reason: CloseReason) -> Option<Event> {
        self.entry.live.then(|| Event::Closed {
            sender: self.entry.notification.sender.clone(),
            id: self.entry.id,
            reason,
        })
    }
}

pub(crate) struct Center {
    settings: Settings,
    active: VecDeque<Pending>,
    history: VecDeque<Entry>,
    next_id: u32,
    dnd: bool,
}

impl Center {
    pub(crate) fn new(settings: Settings) -> Self {
        Self {
            settings,
            active: VecDeque::new(),
            history: VecDeque::new(),
            next_id: 1,
            dnd: false,
        }
    }

    pub(crate) fn reconfigure(&mut self, settings: Settings) {
        self.settings = settings;
        self.history.truncate(self.settings.history_limit);
    }

    pub(crate) fn notify(&mut self, request: Request, now: Instant) -> (u32, Vec<Event>) {
        let mut events = self.expire(now);
        let replacement = self.active.iter().any(|pending| {
            pending.entry.live
                && pending.entry.id == request.replaces_id
                && pending.entry.notification.sender == request.sender
        });
        let id = if replacement {
            let id = request.replaces_id;
            self.active.retain(|pending| pending.entry.id != id);
            self.history.retain(|entry| entry.id != id);
            id
        } else {
            self.allocate_id()
        };

        let policy = self.settings.policy(&request);
        let group = policy.group.then(|| {
            request
                .desktop_entry
                .as_deref()
                .filter(|name| !name.is_empty())
                .unwrap_or(&request.app_name)
                .to_owned()
        });
        let mut entry = Entry {
            id,
            notification: Rc::new(request),
            verified_desktop_id: Rc::default(),
            group,
            live: false,
        };
        if policy.visibility != Visibility::Hidden && !entry.notification.transient {
            self.history.push_front(entry.clone());
            self.history.truncate(self.settings.history_limit);
        }

        entry.live = true;
        events.extend(self.push(Pending {
            entry,
            deadline: policy.timeout.and_then(|timeout| now.checked_add(timeout)),
            popup: !self.dnd && policy.visibility == Visibility::Popup,
            dismiss_after_action: false,
        }));
        (id, events)
    }

    fn allocate_id(&mut self) -> u32 {
        loop {
            let id = self.next_id;
            self.next_id = id.checked_add(1).unwrap_or(1);
            if !self.active.iter().any(|pending| pending.entry.id == id)
                && !self.history.iter().any(|entry| entry.id == id)
            {
                return id;
            }
        }
    }

    fn push(&mut self, pending: Pending) -> Option<Event> {
        self.active.push_front(pending);
        if self.active.len() > MAX_ACTIVE {
            return self.active.pop_back()?.close(CloseReason::Undefined);
        }
        None
    }

    pub(crate) fn icon_target(&self, id: u32) -> Option<Rc<Request>> {
        self.active
            .iter()
            .find(|entry| entry.entry.id == id)
            .map(|entry| entry.entry.notification.clone())
    }

    pub(crate) fn update_image(&mut self, original: &Rc<Request>, image: Image) {
        let replacement = Rc::new(Request {
            image: Some(image),
            ..original.as_ref().clone()
        });
        for entry in self
            .active
            .iter_mut()
            .map(|pending| &mut pending.entry)
            .chain(&mut self.history)
        {
            if Rc::ptr_eq(&entry.notification, original) {
                entry.notification = replacement.clone();
            }
        }
    }

    pub(crate) fn close(&mut self, sender: &str, id: u32) -> Vec<Event> {
        self.remove(
            |pending| {
                pending.entry.live
                    && pending.entry.id == id
                    && pending.entry.notification.sender == sender
            },
            CloseReason::ClosedByCall,
        )
        .into_iter()
        .collect()
    }

    pub(crate) fn dismiss(&mut self, id: u32) -> Vec<Event> {
        self.remove(
            |pending| pending.popup && pending.entry.id == id,
            CloseReason::Dismissed,
        )
        .into_iter()
        .collect()
    }

    fn remove(
        &mut self,
        predicate: impl FnMut(&Pending) -> bool,
        reason: CloseReason,
    ) -> Option<Event> {
        let index = self.active.iter().position(predicate)?;
        self.active.remove(index)?.close(reason)
    }

    pub(crate) fn invoke(&mut self, id: u32, action_key: &str, now: Instant) -> Vec<Event> {
        if !self
            .visible()
            .any(|entry| entry.id == id && entry.can_invoke_actions())
        {
            return Vec::new();
        }
        self.invoke_live(id, action_key, now)
    }

    pub(crate) fn has_history_default(&self, id: u32) -> bool {
        self.live_action(id, "default").is_some()
    }

    pub(crate) fn invoke_history_default(&mut self, id: u32, now: Instant) -> Vec<Event> {
        if !self.history.iter().any(|entry| entry.id == id) {
            return Vec::new();
        }
        self.invoke_live(id, "default", now)
    }

    fn live_action(&self, id: u32, action_key: &str) -> Option<usize> {
        self.active.iter().position(|pending| {
            let entry = &pending.entry;
            entry.id == id
                && !pending.dismiss_after_action
                && entry.can_invoke_actions()
                && entry
                    .notification
                    .actions
                    .iter()
                    .any(|action| action.key == action_key)
        })
    }

    fn invoke_live(&mut self, id: u32, action_key: &str, now: Instant) -> Vec<Event> {
        let Some(index) = self.live_action(id, action_key) else {
            return Vec::new();
        };
        let pending = &mut self.active[index];
        if !pending.entry.notification.resident {
            // Give action callbacks time to close their notification themselves.
            pending.popup = false;
            pending.dismiss_after_action = true;
            pending.deadline = Some(now + ACTION_CLOSE_GRACE);
        }
        vec![Event::ActionInvoked {
            sender: pending.entry.notification.sender.clone(),
            id,
            key: action_key.to_owned(),
        }]
    }

    pub(crate) fn restore(&mut self, id: u32, now: Instant) -> Vec<Event> {
        let mut events = self.expire(now);
        if self.dnd {
            return events;
        }
        let history = self.history.iter().find(|entry| entry.id == id);
        if let Some(index) = self
            .active
            .iter()
            .position(|pending| pending.entry.id == id)
        {
            if !self.active[index].dismiss_after_action
                && (self.active[index].popup || history.is_some())
                && let Some(mut pending) = self.active.remove(index)
            {
                pending.popup = true;
                self.active.push_front(pending);
            }
            return events;
        }
        if let Some(entry) = history.cloned() {
            let deadline = now.checked_add(entry.notification.urgency.default_timeout());
            events.extend(self.push(Pending {
                entry,
                deadline,
                popup: true,
                dismiss_after_action: false,
            }));
        }
        events
    }

    pub(crate) fn expire(&mut self, now: Instant) -> Vec<Event> {
        let mut events = Vec::new();
        self.active.retain(|pending| {
            let expired = pending.deadline.is_some_and(|deadline| deadline <= now);
            if expired {
                let reason = if pending.dismiss_after_action {
                    CloseReason::Dismissed
                } else {
                    CloseReason::Expired
                };
                events.extend(pending.close(reason));
            }
            !expired
        });
        events
    }

    pub(crate) fn set_dnd(&mut self, enabled: bool) -> Vec<Event> {
        self.dnd = enabled;
        if enabled {
            self.active.retain(|pending| pending.entry.live);
            for pending in &mut self.active {
                pending.popup = false;
            }
        }
        Vec::new()
    }

    pub(crate) fn dnd(&self) -> bool {
        self.dnd
    }

    pub(crate) fn visible(&self) -> impl Iterator<Item = &Entry> {
        self.popups().take(self.settings.max_visible)
    }

    pub(crate) fn visible_total_count(&self) -> usize {
        self.popups().count()
    }

    fn popups(&self) -> impl Iterator<Item = &Entry> {
        self.active
            .iter()
            .filter(|pending| pending.popup)
            .map(|pending| &pending.entry)
    }

    pub(crate) fn history(&self) -> impl Iterator<Item = &Entry> {
        self.history.iter()
    }

    pub(crate) fn clear_history(&mut self) {
        self.history.clear();
    }

    pub(crate) fn latest_history_id(&self) -> Option<u32> {
        self.history.front().map(|entry| entry.id)
    }

    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.active.iter().filter_map(|entry| entry.deadline).min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_file_icon_cannot_modify_a_replacement() {
        let now = Instant::now();
        let mut center = Center::new(Settings::default());
        let (id, _) = center.notify(request(":1.1"), now);
        let original = center.icon_target(id).expect("original notification");
        let mut replacement = request(":1.1");
        replacement.replaces_id = id;
        replacement.summary = "updated".into();
        assert_eq!(center.notify(replacement, now).0, id);
        center.update_image(
            &original,
            Image {
                width: 1,
                height: 1,
                stride: 4,
                has_alpha: true,
                bytes: vec![0; 4],
            },
        );
        assert!(
            center
                .history()
                .next()
                .expect("replacement history")
                .notification
                .image
                .is_none()
        );
        assert!(
            center
                .visible()
                .next()
                .expect("replacement popup")
                .notification
                .image
                .is_none()
        );
    }

    #[test]
    fn history_launch_verification_is_scoped_to_one_revision() {
        let now = Instant::now();
        let mut center = Center::new(Settings::default());
        let (id, _) = center.notify(request(":1.1"), now);
        let original = Rc::downgrade(&center.history().next().unwrap().verified_desktop_id);
        center.notify(
            Request {
                replaces_id: id,
                ..request(":1.1")
            },
            now,
        );
        assert!(original.upgrade().is_none());
        assert!(
            center
                .history()
                .next()
                .unwrap()
                .verified_desktop_id
                .get()
                .is_none()
        );
    }

    fn request(sender: &str) -> Request {
        Request {
            app_name: "Sample App".to_owned(),
            sender: sender.to_owned(),
            actions: vec![Action {
                key: "default".to_owned(),
                label: "Open".to_owned(),
            }],
            ..Request::default()
        }
    }

    fn closed(sender: &str, id: u32, reason: CloseReason) -> Event {
        Event::Closed {
            sender: sender.to_owned(),
            id,
            reason,
        }
    }

    #[test]
    fn clearing_history_keeps_active_notifications_and_dnd_state() {
        let now = Instant::now();
        let mut center = Center::new(Settings::default());
        let (first, _) = center.notify(request(":1.1"), now);
        assert_eq!(center.visible().count(), 1);
        center.set_dnd(true);
        center.notify(request(":1.2"), now);
        assert_eq!(center.history().count(), 2);
        center.clear_history();
        assert!(center.dnd());
        assert!(center.history().next().is_none());
        assert!(center.visible().next().is_none());
        assert_eq!(center.close(":1.1", first).len(), 1);
        center.notify(request(":1.2"), now);
        assert_eq!(center.history().count(), 1);
    }

    #[test]
    fn projects_the_newest_popups_and_caps_history() {
        let mut center = Center::new(Settings::default());
        let now = Instant::now();
        let ids: Vec<_> = (0..51)
            .map(|_| center.notify(request(":1.1"), now).0)
            .collect();

        assert_eq!(center.history().count(), 50);
        assert_eq!(center.latest_history_id(), ids.last().copied());
        assert_eq!(center.visible_total_count(), 51);
        assert!(
            center
                .visible()
                .map(|entry| entry.id)
                .eq(ids.iter().rev().take(4).copied())
        );
        let latest = ids[50];
        assert_eq!(
            center.dismiss(latest),
            [closed(":1.1", latest, CloseReason::Dismissed)]
        );
        assert!(
            center
                .visible()
                .map(|entry| entry.id)
                .eq(ids[..50].iter().rev().take(4).copied())
        );

        center.reconfigure(Settings {
            max_visible: 2,
            history_limit: 1,
            ..Settings::default()
        });
        assert_eq!(center.visible().count(), 2);
        assert_eq!(center.history().count(), 1);
    }

    #[test]
    fn timeout_defaults_explicit_values_and_critical_override() {
        let mut center = Center::new(Settings::default());
        let now = Instant::now();
        let normal = center.notify(request(":1.1"), now).0;
        let low = center
            .notify(
                Request {
                    urgency: Urgency::Low,
                    ..request(":1.1")
                },
                now,
            )
            .0;
        let critical = center
            .notify(
                Request {
                    urgency: Urgency::Critical,
                    timeout_ms: 0,
                    ..request(":1.1")
                },
                now,
            )
            .0;
        let sticky = center
            .notify(
                Request {
                    timeout_ms: 0,
                    ..request(":1.1")
                },
                now,
            )
            .0;
        let short = center
            .notify(
                Request {
                    timeout_ms: 250,
                    ..request(":1.1")
                },
                now,
            )
            .0;
        assert_eq!(
            center.next_deadline(),
            Some(now + Duration::from_millis(250))
        );
        assert_eq!(
            center.expire(now + Duration::from_millis(250)),
            [closed(":1.1", short, CloseReason::Expired)]
        );
        assert_eq!(
            center.expire(now + Duration::from_secs(2)),
            [
                closed(":1.1", critical, CloseReason::Expired),
                closed(":1.1", low, CloseReason::Expired),
            ]
        );
        assert_eq!(
            center.expire(now + Duration::from_secs(6)),
            [closed(":1.1", normal, CloseReason::Expired)]
        );
        assert_eq!(center.next_deadline(), None);
        assert_eq!(
            center.visible().map(|entry| entry.id).collect::<Vec<_>>(),
            [sticky]
        );
    }

    #[test]
    fn replaces_and_closes_only_the_senders_live_notification() {
        let mut center = Center::new(Settings::default());
        let now = Instant::now();
        let original = center.notify(request(":1.1"), now).0;
        let other = center
            .notify(
                Request {
                    replaces_id: original,
                    ..request(":1.2")
                },
                now,
            )
            .0;
        assert_ne!(original, other);
        assert!(center.close(":1.2", original).is_empty());
        assert_eq!(
            center.notify(
                Request {
                    replaces_id: original,
                    summary: "Updated".to_owned(),
                    ..request(":1.1")
                },
                now
            ),
            (original, Vec::new())
        );
        assert_eq!(
            center.visible().next().unwrap().notification.summary,
            "Updated"
        );
        assert_eq!(center.history().count(), 2);
        assert_eq!(
            center.close(":1.1", original),
            [closed(":1.1", original, CloseReason::ClosedByCall)]
        );
        assert!(center.close(":1.1", original).is_empty());
        assert_ne!(
            center
                .notify(
                    Request {
                        replaces_id: original,
                        ..request(":1.1")
                    },
                    now
                )
                .0,
            original
        );
    }

    #[test]
    fn dnd_preserves_close_and_expiry_but_does_not_replay_or_invoke_history() {
        let mut center = Center::new(Settings::default());
        let now = Instant::now();
        let before = center.notify(request(":1.1"), now).0;
        assert!(center.set_dnd(true).is_empty());
        assert!(center.dnd());
        let during = center.notify(request(":1.1"), now).0;
        assert_eq!(center.visible().count(), 0);
        assert_eq!(center.history().count(), 2);
        assert!(center.restore(before, now).is_empty());
        assert_eq!(center.visible().count(), 0);
        assert!(center.set_dnd(false).is_empty());
        assert_eq!(center.visible().count(), 0);
        assert_eq!(
            center.close(":1.1", during),
            [closed(":1.1", during, CloseReason::ClosedByCall)]
        );
        assert_eq!(
            center.expire(now + Duration::from_secs(6)),
            [closed(":1.1", before, CloseReason::Expired)]
        );

        assert!(
            center
                .restore(before, now + Duration::from_secs(6))
                .is_empty()
        );
        assert!(!center.visible().next().unwrap().can_invoke_actions());
        assert!(center.invoke(before, "default", now).is_empty());
        assert!(center.dismiss(before).is_empty());
        assert_eq!(center.visible().count(), 0);

        let live = center.notify(request(":1.1"), now).0;
        assert!(center.invoke(live, "unknown", now).is_empty());
        assert_eq!(
            center.invoke(live, "default", now),
            [Event::ActionInvoked {
                sender: ":1.1".to_owned(),
                id: live,
                key: "default".to_owned()
            }]
        );
        assert_eq!(center.visible().count(), 0);
        assert!(center.restore(live, now).is_empty());
        assert_eq!(center.visible().count(), 0);
        assert!(center.expire(now).is_empty());
        assert_eq!(
            center.expire(now + ACTION_CLOSE_GRACE),
            [closed(":1.1", live, CloseReason::Dismissed)]
        );
    }

    #[test]
    fn restore_promotes_a_live_notification_and_preserves_actions_and_close() {
        let now = Instant::now();
        let mut center = Center::new(Settings::default());
        center.set_dnd(true);
        let (id, _) = center.notify(
            Request {
                resident: true,
                timeout_ms: 20_000,
                ..request(":1.1")
            },
            now,
        );
        center.set_dnd(false);
        assert!(center.visible().next().is_none());

        let restored_at = now + Duration::from_secs(3);
        assert!(center.restore(id, restored_at).is_empty());
        assert_eq!(center.active.len(), 1);
        assert_eq!(center.next_deadline(), Some(now + Duration::from_secs(20)));
        assert_eq!(
            center.invoke(id, "default", restored_at),
            [Event::ActionInvoked {
                sender: ":1.1".into(),
                id,
                key: "default".into(),
            }]
        );
        assert_eq!(center.visible().next().unwrap().id, id);
        assert_eq!(
            center.close(":1.1", id),
            [closed(":1.1", id, CloseReason::ClosedByCall)]
        );
        assert!(center.visible().next().is_none());
        assert!(center.close(":1.1", id).is_empty());
    }

    #[test]
    fn history_default_action_works_during_dnd_and_cannot_be_replayed() {
        let now = Instant::now();
        let mut center = Center::new(Settings::default());
        center.set_dnd(true);
        let (id, _) = center.notify(request(":1.1"), now);
        assert!(center.visible().next().is_none());
        assert!(center.has_history_default(id));
        assert!(center.invoke(id, "default", now).is_empty());
        assert_eq!(
            center.invoke_history_default(id, now),
            [Event::ActionInvoked {
                sender: ":1.1".into(),
                id,
                key: "default".into()
            }],
        );
        assert!(!center.has_history_default(id));
        assert!(center.invoke_history_default(id, now).is_empty());
        assert!(center.close(":1.2", id).is_empty());
        assert_eq!(
            center.close(":1.1", id),
            [closed(":1.1", id, CloseReason::ClosedByCall)]
        );
        assert!(center.expire(now + ACTION_CLOSE_GRACE).is_empty());
        assert_eq!(center.history().count(), 1);
    }

    #[test]
    fn resident_action_keeps_the_notification_live() {
        let now = Instant::now();
        let mut center = Center::new(Settings::default());
        let (id, _) = center.notify(
            Request {
                resident: true,
                ..request(":1.1")
            },
            now,
        );
        assert_eq!(
            center.invoke(id, "default", now),
            [Event::ActionInvoked {
                sender: ":1.1".to_owned(),
                id,
                key: "default".to_owned(),
            }]
        );
        assert_eq!(center.visible().next().unwrap().id, id);
        assert_eq!(
            center.close(":1.1", id),
            [closed(":1.1", id, CloseReason::ClosedByCall)]
        );
    }

    #[test]
    fn matching_rules_override_fields_in_order_and_transient_skips_history() {
        let mut center = Center::new(Settings {
            rules: vec![
                Rule {
                    app: Some("org.example.Sample".to_owned()),
                    timeout_ms: Some(4000),
                    visibility: Some(Visibility::Hidden),
                    group: Some(false),
                    ..Rule::default()
                },
                Rule {
                    category: Some("mail.arrived".to_owned()),
                    urgency: Some(Urgency::Low),
                    visibility: Some(Visibility::HistoryOnly),
                    ..Rule::default()
                },
            ],
            ..Settings::default()
        });
        let now = Instant::now();
        let via_rule = center
            .notify(
                Request {
                    desktop_entry: Some("org.example.Sample".to_owned()),
                    category: Some("mail.arrived".to_owned()),
                    urgency: Urgency::Low,
                    ..request(":1.1")
                },
                now,
            )
            .0;
        assert_eq!(center.latest_history_id(), Some(via_rule));
        assert!(center.history().next().unwrap().group.is_none());
        assert_eq!(center.visible().count(), 0);
        assert_eq!(center.next_deadline(), Some(now + Duration::from_secs(4)));

        center.notify(
            Request {
                desktop_entry: Some("org.example.Sample".to_owned()),
                ..request(":1.1")
            },
            now,
        );
        assert_eq!(center.latest_history_id(), Some(via_rule));
        center.notify(
            Request {
                transient: true,
                ..request(":1.1")
            },
            now,
        );
        assert_eq!(center.latest_history_id(), Some(via_rule));
        assert_eq!(
            center.visible().next().unwrap().group.as_deref(),
            Some("Sample App")
        );
    }
}
