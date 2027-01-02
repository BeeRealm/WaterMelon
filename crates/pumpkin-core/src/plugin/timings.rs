//! Opt-in elapsed time for completed plugin callbacks. Concurrent and nested calls can overlap.

use std::{
    collections::HashMap,
    sync::{
        Arc, LazyLock, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use arc_swap::ArcSwap;

use super::PluginManager;
use crate::command::context::CommandContext;
use crate::command::node::{
    Command,
    detached::{CommandDetachedNode, DetachedNode},
};

// The dispatcher can merge subcommands from different plugins under one root.
// Attach ownership to the executor before the merge and before aliases clone it.
pub(super) fn instrument_command(root: &mut CommandDetachedNode, owner: &str) {
    let owner: Arc<str> = owner.into();
    let name: Arc<str> = root.meta.literal.to_ascii_lowercase().into();
    let wrap = |slot: &mut Option<Command>| {
        if let Some(command) = slot.take() {
            let owner = Arc::clone(&owner);
            let name = Arc::clone(&name);
            *slot = Some(Arc::new(move |context: &CommandContext| {
                let timer = context
                    .source
                    .server
                    .as_ref()
                    .and_then(|s| s.plugin_manager.callback_timer());
                let result = command.execute(context);
                if let Some(timer) = timer {
                    timer.finish(&owner, CallbackKind::Command, &name);
                }
                result
            }));
        }
    };
    wrap(&mut root.owned.command);
    let mut pending: Vec<_> = root.children.values_mut().collect();
    while let Some(node) = pending.pop() {
        let (owned, children) = match node {
            DetachedNode::Command(n) => (&mut n.owned, &mut n.children),
            DetachedNode::Literal(n) => (&mut n.owned, &mut n.children),
            DetachedNode::Argument(n) => (&mut n.owned, &mut n.children),
        };
        wrap(&mut owned.command);
        pending.extend(children.values_mut());
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CallbackKind {
    BlockingEvent,
    ReadOnlyEvent,
    Command,
    ScheduledTask,
    Ipc,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CallbackTime {
    pub calls: u64,
    pub total: Duration,
    pub longest: Duration,
}

pub type Breakdown = HashMap<CallbackKind, HashMap<String, CallbackTime>>;

pub(crate) struct Capture {
    deadline: Instant,
    stopped: AtomicBool,
    plugins: HashMap<String, Mutex<Breakdown>>,
}

// Native libraries each link pumpkin-core. Keep the registry and all ArcSwap operations
// in the host, including reads from callbacks dispatched by a native library.
trait Sessions: Sync {
    fn current(&self, id: u64) -> Option<Arc<Capture>>;
    fn claim(&self, id: u64, capture: &Arc<Capture>) -> bool;
    fn remove(&self, id: u64);
}

type Captures = HashMap<u64, Arc<Capture>>;

impl Sessions for ArcSwap<Captures> {
    fn current(&self, id: u64) -> Option<Arc<Capture>> {
        self.load().get(&id).cloned()
    }

    fn claim(&self, id: u64, capture: &Arc<Capture>) -> bool {
        let previous = self.rcu(|current| {
            let mut next = (**current).clone();
            next.entry(id).or_insert_with(|| Arc::clone(capture));
            Arc::new(next)
        });
        !previous.contains_key(&id)
    }

    fn remove(&self, id: u64) {
        self.rcu(|current| {
            let mut next = (**current).clone();
            next.remove(&id);
            Arc::new(next)
        });
    }
}

pub(crate) struct Registry {
    pub(super) next_manager: AtomicU64,
    active: AtomicU64,
    sessions: &'static dyn Sessions,
}

#[unsafe(no_mangle)]
pub(crate) static PUMPKIN_CALLBACK_TIMINGS_V2: OnceLock<&'static Registry> = OnceLock::new();

pub(crate) fn registry() -> &'static Registry {
    static SESSIONS: LazyLock<ArcSwap<Captures>> = LazyLock::new(ArcSwap::default);
    static HOST: LazyLock<Registry> = LazyLock::new(|| Registry {
        next_manager: AtomicU64::new(0),
        active: AtomicU64::new(0),
        sessions: &*SESSIONS,
    });
    PUMPKIN_CALLBACK_TIMINGS_V2.get_or_init(|| &*HOST)
}

/// Dropping the recording detaches it. In-flight callbacks keep their original capture.
pub struct Recording {
    manager: u64,
    capture: Arc<Capture>,
}

impl Drop for Recording {
    fn drop(&mut self) {
        let registry = registry();
        registry.sessions.remove(self.manager);
        registry.active.fetch_sub(1, Ordering::Release);
    }
}

impl Recording {
    /// Freeze all plugin counters together before copying any one of them.
    #[must_use]
    pub fn finish(self) -> (Instant, HashMap<String, Breakdown>) {
        self.capture.stopped.store(true, Ordering::Release);
        let end = Instant::now().min(self.capture.deadline);
        (end, self.snapshot())
    }

    #[must_use]
    pub fn snapshot(&self) -> HashMap<String, Breakdown> {
        self.capture
            .plugins
            .iter()
            .map(|(name, times)| {
                (
                    name.clone(),
                    times.lock().unwrap_or_else(PoisonError::into_inner).clone(),
                )
            })
            .collect()
    }
}

impl PluginManager {
    /// Records plugins active at the start. Returns `None` for a busy manager or an
    /// older native host that did not connect the timing registry.
    #[must_use]
    pub fn record_callbacks(&self, deadline: Instant) -> Option<Recording> {
        let registry = PUMPKIN_CALLBACK_TIMINGS_V2.get()?;
        let plugins = self
            .active_plugins()
            .into_iter()
            .map(|plugin| (plugin.name, Mutex::default()))
            .collect();
        let capture = Arc::new(Capture {
            deadline,
            stopped: AtomicBool::new(false),
            plugins,
        });
        if !registry.sessions.claim(self.id, &capture) {
            return None;
        }
        registry.active.fetch_add(1, Ordering::Release);
        Some(Recording {
            manager: self.id,
            capture,
        })
    }

    #[must_use]
    pub fn callback_timer(&self) -> Option<CallbackTimer> {
        let registry = PUMPKIN_CALLBACK_TIMINGS_V2.get()?;
        if registry.active.load(Ordering::Acquire) == 0 {
            return None;
        }
        let capture = registry.sessions.current(self.id)?;
        let start = Instant::now();
        (start < capture.deadline).then_some(CallbackTimer { capture, start })
    }
}

pub struct CallbackTimer {
    capture: Arc<Capture>,
    start: Instant,
}

impl CallbackTimer {
    /// Only pass registered event or command names, never command input or message data.
    pub fn finish(self, owner: &str, kind: CallbackKind, name: &str) {
        let end = Instant::now();
        if end > self.capture.deadline {
            return;
        }
        let Some(times) = self.capture.plugins.get(owner) else {
            return;
        };
        let elapsed = end.duration_since(self.start);
        let mut times = times.lock().unwrap_or_else(PoisonError::into_inner);
        if self.capture.stopped.load(Ordering::Acquire) {
            return;
        }
        let group = times.entry(kind).or_default();
        let time = if let Some(time) = group.get_mut(name) {
            time
        } else {
            group.entry(name.to_owned()).or_default()
        };
        time.calls += 1;
        time.total += elapsed;
        time.longest = time.longest.max(elapsed);
    }
}
