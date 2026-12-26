//! Browser-local decisions for CEF's OnBeforeDownload callback. Returning true
//! transfers responsibility to us. Destroying an unexecuted continuation cancels
//! the download in both Alloy and Chrome. Always release it outside the locks.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use crate::browser::{DownloadRequestEvent, EventQueuesHandle};

const MAX_PENDING: usize = 16;
const TIMEOUT: Duration = Duration::from_secs(60);

thread_local! {
    static CONTROLLERS: RefCell<Vec<Weak<ControllerInner>>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone)]
pub(crate) struct DownloadController(Arc<ControllerInner>);

struct ControllerInner {
    state: Mutex<State>,
    events: EventQueuesHandle,
}

struct State {
    enabled: bool,
    pending: HashMap<u32, Pending>,
}

struct Pending {
    deadline: Instant,
    resume: Box<dyn FnOnce(&str) + Send>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl DownloadController {
    pub(crate) fn new(events: EventQueuesHandle, enabled: bool) -> Self {
        let inner = Arc::new(ControllerInner {
            state: Mutex::new(State {
                enabled,
                pending: HashMap::new(),
            }),
            events,
        });
        if enabled {
            CONTROLLERS.with_borrow_mut(|controllers| {
                controllers.retain(|controller| controller.strong_count() > 0);
                controllers.push(Arc::downgrade(&inner));
            });
        }
        Self(inner)
    }

    pub(crate) fn enabled(&self) -> bool {
        lock(&self.0.state).enabled
    }

    pub(crate) fn request(
        &self,
        event: DownloadRequestEvent,
        resume: impl FnOnce(&str) + Send + 'static,
    ) {
        let mut state = lock(&self.0.state);
        if !state.enabled
            || state.pending.len() >= MAX_PENDING
            || state.pending.contains_key(&event.id)
        {
            return;
        }
        state.pending.insert(
            event.id,
            Pending {
                deadline: Instant::now() + TIMEOUT,
                resume: Box::new(resume),
            },
        );
        lock(&self.0.events).download_requests.push_back(event);
    }

    pub(crate) fn is_pending(&self, id: u32) -> bool {
        lock(&self.0.state)
            .pending
            .get(&id)
            .is_some_and(|p| Instant::now() < p.deadline)
    }

    /// Recheck at dispatch because the listener or the request may have gone
    /// away since CEF queued the event.
    pub(crate) fn prepare_signal(&self, id: u32, has_listener: bool) -> bool {
        if !has_listener {
            self.cancel(id);
            return false;
        }
        self.is_pending(id)
    }

    fn take(&self, id: u32) -> Option<Pending> {
        let mut state = lock(&self.0.state);
        let request = state.pending.remove(&id)?;
        lock(&self.0.events)
            .download_requests
            .retain(|event| event.id != id);
        drop(state);
        (Instant::now() < request.deadline).then_some(request)
    }

    pub(crate) fn accept(&self, id: u32, path: &str) -> bool {
        let file = Path::new(path);
        if !file.is_absolute()
            || file.file_name().is_none()
            || path.contains('\0')
            || path.ends_with(std::path::is_separator)
            || path.rsplit(std::path::is_separator).next() == Some(".")
        {
            return false;
        }
        let Some(request) = self.take(id) else {
            return false;
        };
        (request.resume)(path);
        true
    }

    pub(crate) fn cancel(&self, id: u32) -> bool {
        self.take(id).is_some()
    }

    pub(crate) fn close(&self) {
        let mut state = lock(&self.0.state);
        state.enabled = false;
        let canceled = std::mem::take(&mut state.pending);
        lock(&self.0.events).download_requests.clear();
        drop(state);
        drop(canceled);
    }

    fn expire(&self, now: Instant) {
        let mut state = lock(&self.0.state);
        let expired: Vec<_> = state.pending.extract_if(|_, p| now >= p.deadline).collect();
        if !expired.is_empty() {
            lock(&self.0.events)
                .download_requests
                .retain(|event| state.pending.contains_key(&event.id));
        }
        drop(state);
        drop(expired);
    }
}

/// The process-wide pump keeps deadlines running while a node is paused.
pub(crate) fn expire_pending() {
    let controllers = CONTROLLERS.with_borrow_mut(|registered| {
        registered.retain(|controller| controller.strong_count() > 0);
        registered
            .iter()
            .filter_map(Weak::upgrade)
            .collect::<Vec<_>>()
    });
    let now = Instant::now();
    for inner in controllers {
        DownloadController(inner).expire(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::EventQueues;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn controller(enabled: bool) -> DownloadController {
        DownloadController::new(Arc::new(Mutex::new(EventQueues::default())), enabled)
    }

    fn event(id: u32) -> DownloadRequestEvent {
        DownloadRequestEvent {
            id,
            url: String::new(),
            original_url: String::new(),
            suggested_file_name: String::new(),
            mime_type: String::new(),
            total_bytes: -1,
        }
    }

    fn destination() -> &'static str {
        if cfg!(windows) {
            r"C:\downloads\file.bin"
        } else {
            "/downloads/file.bin"
        }
    }

    #[test]
    fn decision_is_browser_local_and_continues_once_without_locks() {
        let a = controller(true);
        let b = controller(true);
        let check = a.clone();
        let called = Arc::new(AtomicUsize::new(0));
        let count = called.clone();
        a.request(event(1), move |path| {
            assert_eq!(path, destination());
            assert!(check.0.state.try_lock().is_ok());
            assert!(check.0.events.try_lock().is_ok());
            count.fetch_add(1, Ordering::Relaxed);
        });
        b.request(event(1), |_| unreachable!());
        for path in [
            "",
            "relative.bin",
            "user://file.bin",
            "/",
            "/dir/",
            "/dir/.",
            "/dir/..",
            "/file\0.bin",
        ] {
            assert!(!a.accept(1, path));
            assert!(a.is_pending(1));
        }
        assert!(a.accept(1, destination()));
        assert!(!a.accept(1, destination()));
        assert!(!a.cancel(1));
        assert_eq!(called.load(Ordering::Relaxed), 1);
        assert!(b.cancel(1));
        assert!(!b.cancel(1));
        assert!(!b.accept(1, destination()));
    }

    #[test]
    fn deadlines_close_and_disabled_resources_release_continuations() {
        let c = controller(true);
        let retained = Arc::new(());
        let token = retained.clone();
        c.request(event(2), move |_| drop(token));
        assert_eq!(Arc::strong_count(&retained), 2);
        c.expire(Instant::now() + TIMEOUT);
        assert!(!c.accept(2, destination()));
        assert_eq!(Arc::strong_count(&retained), 1);
        assert!(lock(&c.0.events).download_requests.is_empty());
        let token = retained.clone();
        c.request(event(3), move |_| drop(token));
        c.close();
        c.close();
        assert_eq!(Arc::strong_count(&retained), 1);
        for disabled in [c, controller(false)] {
            assert!(!disabled.enabled());
            disabled.request(event(4), |_| unreachable!());
            assert!(!disabled.is_pending(4));
            assert!(lock(&disabled.0.events).download_requests.is_empty());
        }
    }

    #[test]
    fn duplicate_ids_and_overflow_never_replace_pending_decisions() {
        let c = controller(true);
        for id in 0..MAX_PENDING as u32 {
            c.request(event(id), |_| {});
            c.request(event(id), |_| unreachable!());
        }
        c.request(event(100), |_| unreachable!());
        assert!(!c.is_pending(100));
        assert_eq!(lock(&c.0.events).download_requests.len(), MAX_PENDING);
        assert!(c.accept(0, destination()));
    }

    #[test]
    fn unanswered_signals_cannot_be_revived_by_late_listeners_or_answers() {
        let c = controller(true);
        c.request(event(1), |_| unreachable!());
        c.request(event(2), |_| unreachable!());
        let batch = std::mem::take(&mut lock(&c.0.events).download_requests);
        assert_eq!(batch.len(), 2);
        assert!(!c.prepare_signal(1, false));
        assert!(!c.prepare_signal(1, true));
        assert!(!c.cancel(1));
        assert!(c.prepare_signal(2, true));
        // A delayed decision can race ahead of the pump's next expiry pass.
        for request in lock(&c.0.state).pending.values_mut() {
            request.deadline = Instant::now();
        }
        assert!(!c.is_pending(2));
        assert!(!c.accept(2, destination()));
        assert!(!c.cancel(2));
    }
}
