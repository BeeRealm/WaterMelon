//! Opt-in elapsed time for completed plugin callbacks. Concurrent and nested calls can overlap.

use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError},
    time::{Duration, Instant},
};

use arc_swap::ArcSwap;

use super::PluginManager;
use crate::command::context::CommandContext;
use crate::command::node::attached::AttachedNode;

// An alias with arguments starts a child context rooted at the primary command.
// A bare alias executes on the redirecting node itself.
pub(crate) fn plugin_command<'a>(context: &'a CommandContext<'_>) -> Option<(&'a str, &'a str)> {
    let tree = context.tree;
    let node = match &tree[context.root] {
        AttachedNode::Command(root) => root,
        _ => {
            let first = &tree[context.nodes.first()?.node];
            let AttachedNode::Command(command) = first else {
                return None;
            };
            if command.meta.source.is_some() {
                command
            } else {
                let AttachedNode::Command(target) = &tree[tree.resolve(first.redirect()?)?] else {
                    return None;
                };
                target
            }
        }
    };
    Some((node.meta.source.as_deref()?, node.meta.literal.as_ref()))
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
    plugins: HashMap<String, Mutex<Breakdown>>,
}

// Native libraries each link pumpkin-core. Keep the registry and all ArcSwap operations
// in the host, including reads from callbacks dispatched by a native library.
pub(crate) trait Registry: Sync {
    fn current(&self, id: u64) -> Option<Arc<Capture>>;
    fn claim(&self, id: u64, capture: &Arc<Capture>) -> bool;
    fn remove(&self, id: u64);
}

type Captures = HashMap<u64, Arc<Capture>>;

impl Registry for ArcSwap<Captures> {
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

#[unsafe(no_mangle)]
pub(crate) static PUMPKIN_CALLBACK_TIMINGS_V1: OnceLock<&'static dyn Registry> = OnceLock::new();

pub(crate) fn registry() -> &'static dyn Registry {
    static HOST: LazyLock<ArcSwap<Captures>> = LazyLock::new(ArcSwap::default);
    *PUMPKIN_CALLBACK_TIMINGS_V1.get_or_init(|| &*HOST)
}

/// Dropping the recording detaches it. In-flight callbacks keep their original capture.
pub struct Recording {
    manager: u64,
    capture: Arc<Capture>,
}

impl Drop for Recording {
    fn drop(&mut self) {
        registry().remove(self.manager);
    }
}

impl Recording {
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
        let registry = PUMPKIN_CALLBACK_TIMINGS_V1.get()?;
        let plugins = self
            .active_plugins()
            .into_iter()
            .map(|plugin| (plugin.name, Mutex::default()))
            .collect();
        let capture = Arc::new(Capture { deadline, plugins });
        registry.claim(self.id, &capture).then(|| Recording {
            manager: self.id,
            capture,
        })
    }

    #[must_use]
    pub fn callback_timer(&self) -> Option<CallbackTimer> {
        let capture = PUMPKIN_CALLBACK_TIMINGS_V1.get()?.current(self.id)?;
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
