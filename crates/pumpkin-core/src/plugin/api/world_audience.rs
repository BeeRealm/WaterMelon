use std::collections::HashMap;

use pumpkin_macros::Event;
use uuid::Uuid;

bitflags::bitflags! {
    /// Server-wide player features that a native plugin can scope by world.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct WorldAudienceChannels: u8 {
        const TAB = 1 << 0;
        const CHAT = 1 << 1;
        const ANNOUNCEMENTS = 1 << 2;
    }
}

/// Collects opt-in world isolation from native plugins. Isolation applies in both directions.
#[derive(Event, Clone, Default)]
pub struct WorldAudienceEvent {
    isolated_worlds: HashMap<Uuid, WorldAudienceChannels>,
}

impl WorldAudienceEvent {
    /// Adds the channels this plugin isolates for a loaded world's UUID.
    pub fn isolate(&mut self, world: Uuid, channels: WorldAudienceChannels) {
        if !channels.is_empty() {
            self.isolated_worlds
                .entry(world)
                .or_default()
                .insert(channels);
        }
    }

    /// Returns whether these worlds share the given channel.
    #[must_use]
    pub fn shares(&self, first: Uuid, second: Uuid, channel: WorldAudienceChannels) -> bool {
        first == second || (!self.isolates(first, channel) && !self.isolates(second, channel))
    }

    pub(crate) fn isolates(&self, world: Uuid, channel: WorldAudienceChannels) -> bool {
        self.isolated_worlds
            .get(&world)
            .is_some_and(|c| c.intersects(channel))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.isolated_worlds.is_empty()
    }
}
