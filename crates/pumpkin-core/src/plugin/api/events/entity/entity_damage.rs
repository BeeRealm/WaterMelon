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

/// An event that occurs when an entity takes damage.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityDamageEvent {
    pub world: Arc<World>,

    /// The ID of the entity taking damage.
    pub entity_id: i32,

    /// The amount of damage taken.
    pub damage: f32,

    /// The damage type.
    pub damage_type: DamageType,
}

impl EntityDamageEvent {
    #[must_use]
    pub const fn new(
        world: Arc<World>,
        entity_id: i32,
        damage_type: DamageType,
        damage_amount: f32,
    ) -> Self {
        Self {
            world,
            entity_id,
            damage: damage_amount,
            damage_type,
            cancelled: false,
        }
    }
}
