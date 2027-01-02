//! Native-only hook. Deriving `Event` under `api::events` changes the published
//! WIT `event-type` enum and prevents existing plugins from registering events.

use std::sync::Arc;

use pumpkin_data::damage::DamageType;
use pumpkin_macros::{Event, cancellable};

use crate::world::World;

/// Fired after mitigation and totem protection, before syncing zero health or starting death.
/// Cancellation keeps the hit and its costs, but prevents death. A handler may set
/// positive health; otherwise the server restores one health point.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerLethalDamageEvent {
    pub world: Arc<World>,
    pub entity_id: i32,
    pub damage_type: DamageType,
    /// The responsible player, including a projectile's shooter when available.
    pub attacker: Option<uuid::Uuid>,
}
