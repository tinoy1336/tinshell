//! Domain registry and data updates behind the `applets` namespace and socket.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::Value;
use tinshell_ipc::applets::{AppletEnvelope, AppletError, AppletErrorKind};
use tinshell_paths::Paths;

use crate::domains::{self, Domain, MemberResolution, resolve_member};

/// One changed domain member value.
#[derive(Debug, Clone, PartialEq)]
pub struct BackendUpdate {
    pub domain: String,
    pub member: String,
    pub value: Value,
}

impl BackendUpdate {
    pub fn new(domain: impl Into<String>, member: impl Into<String>, value: Value) -> Self {
        Self {
            domain: domain.into(),
            member: member.into(),
            value,
        }
    }

    /// Request path spelling of the update source.
    pub fn path(&self) -> String {
        format!("{} {}", self.domain, self.member)
    }
}

struct Subscription {
    id: u64,
    listener: Box<dyn FnMut(&BackendUpdate)>,
}

/// Registry of OS-domain providers in one process.
pub struct Backend {
    domains: BTreeMap<String, Box<dyn Domain>>,
    latest: BTreeMap<String, BTreeMap<String, Value>>,
    subscriptions: Vec<Subscription>,
    next_subscription: u64,
    wake: crate::domains::events::WakeFlag,
}

impl Default for Backend {
    fn default() -> Self {
        Self::new()
    }
}

impl Backend {
    /// Build a backend with every domain module registered.
    pub fn new() -> Self {
        let mut domains: BTreeMap<String, Box<dyn Domain>> = BTreeMap::new();
        domains::register_all(&mut domains);
        let wake = crate::domains::events::WakeFlag::new();
        for domain in domains.values_mut() {
            domain.attach_wake(wake.clone());
        }
        Self {
            domains,
            latest: BTreeMap::new(),
            subscriptions: Vec::new(),
            next_subscription: 0,
            wake,
        }
    }

    /// Build a backend whose state-backed domains use the app's paths.
    pub fn for_paths(paths: &Paths) -> Self {
        let mut backend = Self::new();
        backend.register_domain(Box::new(crate::domains::power::PowerDomain::for_paths(
            paths,
        )));
        backend.register_domain(Box::new(
            crate::domains::notifications::NotificationsDomain::for_paths(paths),
        ));
        backend
    }

    /// Build a backend with no domains, for tests and custom hosts.
    pub fn empty() -> Self {
        Self {
            domains: BTreeMap::new(),
            latest: BTreeMap::new(),
            subscriptions: Vec::new(),
            next_subscription: 0,
            wake: crate::domains::events::WakeFlag::new(),
        }
    }

    /// Install the host loop wake notifier for queued watcher events.
    pub fn attach_wake_notifier(&self, notifier: Arc<dyn Fn() + Send + Sync>) {
        self.wake.attach_notifier(notifier);
    }

    /// Add or replace one domain provider.
    pub fn register_domain(&mut self, mut domain: Box<dyn Domain>) {
        domain.attach_wake(self.wake.clone());
        self.domains.insert(domain.name().to_string(), domain);
    }

    /// True while a watcher or worker has queued events since the last drain.
    pub fn wake_pending(&self) -> bool {
        self.wake.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Domain names in sorted order.
    pub fn names(&self) -> Vec<&str> {
        self.domains.keys().map(String::as_str).collect()
    }

    /// True when `domain` is registered.
    pub fn has_domain(&self, domain: &str) -> bool {
        self.domains.contains_key(domain)
    }

    /// Registered members for one domain.
    pub fn members(&self, domain: &str) -> Option<&'static [&'static str]> {
        self.domains.get(domain).map(|entry| entry.members())
    }

    /// Resolve a member token in one domain. None when the domain is unknown.
    pub fn resolve(&self, domain: &str, token: &str) -> Option<MemberResolution> {
        let entry = self.domains.get(domain)?;
        Some(resolve_member(domain, entry.members(), token))
    }

    /// Dispatch one member call and return its value or structured error.
    pub fn call_result(
        &mut self,
        domain: &str,
        member: &str,
        args: &[Value],
    ) -> Result<Value, AppletError> {
        if !self.domains.contains_key(domain) {
            return Err(self.unknown_domain(domain));
        }
        let Some(members) = self.members(domain) else {
            return Err(self.unknown_domain(domain));
        };
        let resolution = resolve_member(domain, members, member);
        let Some(resolved) = resolution.name else {
            return Err(unknown_member(
                domain,
                members,
                member,
                &resolution.ambiguous,
            ));
        };
        let Some(entry) = self.domains.get_mut(domain) else {
            return Err(self.unknown_domain(domain));
        };
        entry.call(&resolved, args)
    }

    /// Dispatch one member call and wrap the result in the applet envelope.
    pub fn call(&mut self, domain: &str, member: &str, args: &[Value]) -> AppletEnvelope {
        match self.call_result(domain, member, args) {
            Ok(value) => AppletEnvelope::ok(value),
            Err(error) => AppletEnvelope::Error(error),
        }
    }

    /// Last published value for one member.
    pub fn latest(&self, domain: &str, member: &str) -> Option<&Value> {
        self.latest.get(domain)?.get(member)
    }

    /// Publish one member value immediately.
    pub fn push_update(
        &mut self,
        domain: &str,
        member: &str,
        value: Value,
    ) -> Result<(), AppletError> {
        if !self.domains.contains_key(domain) {
            return Err(self.unknown_domain(domain));
        }
        let Some(members) = self.members(domain) else {
            return Err(self.unknown_domain(domain));
        };
        let resolution = resolve_member(domain, members, member);
        let Some(resolved) = resolution.name else {
            return Err(unknown_member(
                domain,
                members,
                member,
                &resolution.ambiguous,
            ));
        };
        let update = BackendUpdate::new(domain, resolved, value);
        self.publish(&update);
        Ok(())
    }

    /// Drain domain events, publish each one and return every update in order.
    pub fn poll_updates(&mut self) -> Vec<BackendUpdate> {
        let woken = self.wake.swap(false, std::sync::atomic::Ordering::SeqCst);
        let mut collected = Vec::new();
        for (name, domain) in &mut self.domains {
            if !woken && !domain.needs_poll() {
                continue;
            }
            for event in domain.take_events() {
                collected.push(BackendUpdate::new(name.clone(), event.member, event.value));
            }
        }
        for update in &collected {
            self.publish(update);
        }
        collected
    }

    /// Receive every future update. Returns the subscription id.
    pub fn subscribe_updates(&mut self, listener: impl FnMut(&BackendUpdate) + 'static) -> u64 {
        self.next_subscription += 1;
        let id = self.next_subscription;
        self.subscriptions.push(Subscription {
            id,
            listener: Box::new(listener),
        });
        id
    }

    /// Remove an update subscription. False when the id is unknown.
    pub fn unsubscribe_updates(&mut self, id: u64) -> bool {
        let before = self.subscriptions.len();
        self.subscriptions
            .retain(|subscription| subscription.id != id);
        self.subscriptions.len() != before
    }

    fn publish(&mut self, update: &BackendUpdate) {
        self.latest
            .entry(update.domain.clone())
            .or_default()
            .insert(update.member.clone(), update.value.clone());
        for subscription in &mut self.subscriptions {
            (subscription.listener)(update);
        }
    }

    fn unknown_domain(&self, domain: &str) -> AppletError {
        let names: Vec<&str> = self.domains.keys().map(String::as_str).collect();
        AppletError {
            kind: AppletErrorKind::UnknownPath,
            message: format!("unknown domain '{domain}'. Domains: {}", names.join(", ")),
        }
    }
}

fn unknown_member(
    domain: &str,
    members: &[&str],
    token: &str,
    ambiguous: &[String],
) -> AppletError {
    let mut sorted: Vec<&str> = members.to_vec();
    sorted.sort_unstable();
    let listed = if sorted.is_empty() {
        "(none)".to_string()
    } else {
        sorted.join(", ")
    };
    let hint = if ambiguous.is_empty() {
        format!("unknown member '{token}' in domain '{domain}'")
    } else {
        format!("ambiguous '{token}' (candidates: {})", ambiguous.join(", "))
    };
    AppletError {
        kind: AppletErrorKind::UnknownPath,
        message: format!("{hint}. Members: {listed}"),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::json;

    use super::*;
    use crate::domains::DomainEvent;
    use crate::domains::events::WakeFlag;

    struct DemoDomain {
        name: &'static str,
        members: &'static [&'static str],
        events: Arc<Mutex<Vec<DomainEvent>>>,
    }

    impl DemoDomain {
        fn new(name: &'static str, members: &'static [&'static str]) -> Self {
            Self {
                name,
                members,
                events: Arc::new(Mutex::new(Vec::new())),
            }
        }
    }

    impl Domain for DemoDomain {
        fn name(&self) -> &'static str {
            self.name
        }

        fn members(&self) -> &'static [&'static str] {
            self.members
        }

        fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
            match member {
                "demoState" => Ok(json!({"args": args})),
                "failMember" => Err(AppletError {
                    kind: AppletErrorKind::CallFailed,
                    message: "boom".to_string(),
                }),
                "waitMember" => Err(AppletError {
                    kind: AppletErrorKind::NoSample,
                    message: "not sampled".to_string(),
                }),
                other => Err(AppletError {
                    kind: AppletErrorKind::UnknownPath,
                    message: format!("{} unknown member {other}", self.name),
                }),
            }
        }

        fn take_events(&mut self) -> Vec<DomainEvent> {
            let mut queue = self.events.lock().unwrap();
            std::mem::take(&mut *queue)
        }
    }

    #[test]
    fn call_resolves_member_tokens_and_preserves_domain_errors() {
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(DemoDomain::new(
            "demo",
            &["demoState", "failMember", "waitMember"],
        )));
        assert_eq!(
            backend.call_result("demo", "state", &[json!(1)]),
            Ok(json!({"args": [1]}))
        );
        assert_eq!(
            backend.call_result("demo", "fail", &[]),
            Err(AppletError {
                kind: AppletErrorKind::CallFailed,
                message: "boom".to_string(),
            })
        );
        assert_eq!(
            backend.call_result("demo", "wait", &[]).unwrap_err().kind,
            AppletErrorKind::NoSample
        );
        assert_eq!(
            backend
                .call_result("nope", "demoState", &[])
                .unwrap_err()
                .kind,
            AppletErrorKind::UnknownPath
        );
        assert_eq!(
            backend.call_result("demo", "absent", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
    }

    #[test]
    fn ambiguous_token_returns_unknown_path_with_candidates() {
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(DemoDomain::new(
            "wifi",
            &["wifiStatus", "wifiRate"],
        )));
        let error = backend.call_result("wifi", "wifi", &[]).unwrap_err();
        assert_eq!(error.kind, AppletErrorKind::UnknownPath);
        assert!(error.message.contains("wifiStatus"));
        assert!(error.message.contains("wifiRate"));
    }

    #[test]
    fn poll_updates_publishes_domain_events_and_notifies_subscribers() {
        let mut backend = Backend::empty();
        let events = Arc::new(Mutex::new(vec![DomainEvent::new(
            "demoState",
            json!({"level": 3}),
        )]));
        let domain = DemoDomain {
            name: "demo",
            members: &["demoState"],
            events: events.clone(),
        };
        backend.register_domain(Box::new(domain));

        let heard = Arc::new(Mutex::new(Vec::new()));
        let heard_for_listener = heard.clone();
        let id = backend.subscribe_updates(move |update| {
            heard_for_listener.lock().unwrap().push(update.clone());
        });

        let updates = backend.poll_updates();
        assert_eq!(
            updates,
            vec![BackendUpdate::new("demo", "demoState", json!({"level": 3}))]
        );
        assert_eq!(
            backend.latest("demo", "demoState"),
            Some(&json!({"level": 3}))
        );
        assert_eq!(heard.lock().unwrap().clone(), updates);
        assert!(backend.poll_updates().is_empty());

        assert!(backend.unsubscribe_updates(id));
        assert!(!backend.unsubscribe_updates(id));
        events
            .lock()
            .unwrap()
            .push(DomainEvent::new("demoState", json!({"level": 4})));
        let updates = backend.poll_updates();
        assert_eq!(updates.len(), 1);
        assert_eq!(heard.lock().unwrap().len(), 1);
    }

    #[test]
    fn wake_driven_domains_are_skipped_until_woken() {
        struct SleepingDomain {
            wake: Arc<Mutex<Option<WakeFlag>>>,
            calls: Arc<std::sync::atomic::AtomicUsize>,
            events: Arc<Mutex<Vec<DomainEvent>>>,
        }
        impl Domain for SleepingDomain {
            fn name(&self) -> &'static str {
                "sleeping"
            }
            fn members(&self) -> &'static [&'static str] {
                &["state"]
            }
            fn call(&mut self, _member: &str, _args: &[Value]) -> Result<Value, AppletError> {
                Ok(Value::Null)
            }
            fn needs_poll(&self) -> bool {
                false
            }
            fn attach_wake(&mut self, wake: WakeFlag) {
                *self.wake.lock().unwrap() = Some(wake);
            }
            fn take_events(&mut self) -> Vec<DomainEvent> {
                self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                std::mem::take(&mut *self.events.lock().unwrap())
            }
        }
        let shared = Arc::new(Mutex::new(None));
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let events = Arc::new(Mutex::new(Vec::new()));
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(SleepingDomain {
            wake: shared.clone(),
            calls: calls.clone(),
            events: events.clone(),
        }));
        assert!(backend.poll_updates().is_empty());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        events
            .lock()
            .unwrap()
            .push(DomainEvent::new("state", json!(1)));
        assert!(backend.poll_updates().is_empty());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        shared
            .lock()
            .unwrap()
            .as_ref()
            .expect("domain received wake flag")
            .signal();
        let updates = backend.poll_updates();
        assert_eq!(updates.len(), 1);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(backend.poll_updates().is_empty());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn registered_domains_share_the_backend_wake_flag_and_poll_clears_it() {
        struct WakeDomain {
            wake: Arc<Mutex<Option<WakeFlag>>>,
        }
        impl Domain for WakeDomain {
            fn name(&self) -> &'static str {
                "wake"
            }
            fn members(&self) -> &'static [&'static str] {
                &["state"]
            }
            fn call(&mut self, _member: &str, _args: &[Value]) -> Result<Value, AppletError> {
                Ok(Value::Null)
            }
            fn attach_wake(&mut self, wake: WakeFlag) {
                *self.wake.lock().unwrap() = Some(wake);
            }
        }
        let shared = Arc::new(Mutex::new(None));
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(WakeDomain {
            wake: shared.clone(),
        }));
        assert!(!backend.wake_pending());
        shared
            .lock()
            .unwrap()
            .as_ref()
            .expect("domain received wake flag")
            .signal();
        assert!(backend.wake_pending());
        assert!(backend.poll_updates().is_empty());
        assert!(!backend.wake_pending());
    }

    #[test]
    fn backend_wake_notifier_runs_for_domain_signals() {
        struct WakeDomain {
            wake: Arc<Mutex<Option<WakeFlag>>>,
        }
        impl Domain for WakeDomain {
            fn name(&self) -> &'static str {
                "wake"
            }
            fn members(&self) -> &'static [&'static str] {
                &["state"]
            }
            fn call(&mut self, _member: &str, _args: &[Value]) -> Result<Value, AppletError> {
                Ok(Value::Null)
            }
            fn attach_wake(&mut self, wake: WakeFlag) {
                *self.wake.lock().unwrap() = Some(wake);
            }
        }
        let shared = Arc::new(Mutex::new(None));
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(WakeDomain {
            wake: shared.clone(),
        }));
        let notified = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = Arc::clone(&notified);
        backend.attach_wake_notifier(Arc::new(move || {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }));
        shared
            .lock()
            .unwrap()
            .as_ref()
            .expect("domain received wake flag")
            .signal();
        assert_eq!(notified.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn push_update_validates_path_and_updates_latest_value() {
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(DemoDomain::new("demo", &["demoState"])));
        backend
            .push_update("demo", "state", json!({"level": 7}))
            .unwrap();
        assert_eq!(
            backend.latest("demo", "demoState"),
            Some(&json!({"level": 7}))
        );
        assert_eq!(
            backend
                .push_update("demo", "nope", json!(1))
                .unwrap_err()
                .kind,
            AppletErrorKind::UnknownPath
        );
        assert_eq!(
            backend
                .push_update("nope", "demoState", json!(1))
                .unwrap_err()
                .kind,
            AppletErrorKind::UnknownPath
        );
    }
}
