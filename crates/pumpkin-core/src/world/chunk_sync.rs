//! Live chunk update, in-memory snapshot/restore (hotswap), and multi-block-change helpers.
//!
//! Designed for minigame arena resets (e.g. `SkyWars`) and plugin-driven chunk edits:
//! - [`World::resend_chunk`] / [`World::resend_chunks`]: pushes the current in-memory chunk
//!   data to all players currently watching those chunks.
//! - [`World::snapshot_chunks`] / [`World::restore_chunks`]: captures chunk sections,
//!   heightmaps, light data, and pending block entities into memory, then swaps them back
//!   without disk I/O and optionally broadcasts live updates to connected clients.
//! - [`World::send_multi_block_change`] / [`World::apply_and_send_multi_block_change`]:
//!   batches block updates per chunk section using `CMultiBlockUpdate` (Java) and
//!   `CUpdateBlock` (Bedrock) for watching players.

use std::collections::hash_map::Entry;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use pumpkin_data::chunk::ChunkStatus;
use pumpkin_data::{Block, BlockStateId};
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_protocol::ConnectionState;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector2::Vector2;
use pumpkin_util::snapshot::SharedArcOption;
use pumpkin_world::chunk::io::Dirtiable;
use pumpkin_world::chunk::palette::{BiomePalette, BlockPalette};
use pumpkin_world::chunk::{
    ChunkData, ChunkHeightmaps, ChunkLight, ChunkSections, RandomTickMaskBits,
    RandomTickSectionCache,
};
use pumpkin_world::level::SyncChunk;
use pumpkin_world::lighting::runtime::LightChanges;
use pumpkin_world::tick::scheduler::ChunkTickScheduler;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::block::entities::create_block_entity_for_state;
use crate::entity::EntityBase;
use crate::net::ClientPlatform;
use crate::net::java::chunk_data::light::changed_light_packet;
use crate::plugin::loader::native::PUMPKIN_CHUNK_RESEND_V1;
use crate::world::{BlockFlags, World, block_entity_nbt};

/// Options controlling how [`World::restore_chunks_with_options`] restores snapshots.
#[derive(Clone, Copy, Debug)]
pub struct RestoreChunksOptions {
    /// Push updated chunk packets immediately to Java players watching them.
    pub resend: bool,
    /// Create and insert chunks into `loaded_chunks` when a snapshot position is not yet loaded.
    pub load_missing: bool,
    /// Remove live and ticking block entities in restored chunks so they reload cleanly from
    /// each snapshot's `pending_block_entities` (prevents stale chest contents / signs).
    pub clear_block_entities: bool,
    /// Remove non-player entities currently inside the restored chunks (items, arrows, TNT, mobs).
    pub clear_non_player_entities: bool,
}

impl Default for RestoreChunksOptions {
    fn default() -> Self {
        Self {
            resend: true,
            load_missing: true,
            clear_block_entities: true,
            clear_non_player_entities: true,
        }
    }
}

/// An in-memory snapshot of a single loaded chunk's state.
///
/// Can be captured once when an arena loads and restored repeatedly via
/// [`World::restore_chunks`] to perform an instant in-memory hotswap.
#[derive(Clone)]
pub struct ChunkSnapshot {
    /// Chunk coordinates `(x, z)`.
    pub pos: Vector2<i32>,
    /// Cloned block palette sections.
    pub block_sections: Box<[BlockPalette]>,
    /// Cloned biome palette sections.
    pub biome_sections: Box<[BiomePalette]>,
    /// Cloned random-tick cache per section, if initialized.
    pub random_tick_sections: Option<Box<[RandomTickSectionCache]>>,
    /// Bitmask of sections containing randomly ticking blocks or fluids.
    pub randomly_ticking_mask: RandomTickMaskBits,
    /// Cloned chunk heightmaps.
    pub heightmap: ChunkHeightmaps,
    /// Cloned chunk light data.
    pub light: ChunkLight,
    /// Whether lighting was already populated on this chunk.
    pub light_populated: bool,
    /// Cloned pending block entity NBT records keyed by block position.
    pub pending_block_entities: FxHashMap<BlockPos, NbtCompound>,
}

impl World {
    /// Direct plugin edit with chunk-local X/Z and absolute Y. Skip physics and drops,
    /// but keep block entities, heightmaps, lighting and client updates in sync.
    pub fn set_chunk_block_state(
        &self,
        chunk: &ChunkData,
        local: BlockPos,
        state: BlockStateId,
    ) -> Result<(), &'static str> {
        let size = BlockPalette::SIZE as i32;
        let p = local.0;
        if !(0..size).contains(&p.x)
            || !(0..size).contains(&p.z)
            || p.y < chunk.section.min_y
            || p.y >= chunk.section.min_y + chunk.section.count as i32 * size
        {
            return Err("Block outside chunk");
        }
        let pos = BlockPos::new(chunk.x * size + p.x, p.y, chunk.z * size + p.z);
        let new = state.to_block();
        let mut detached = None;
        let previous = chunk
            .set_block_absolute_y_if(p.x as usize, p.y, p.z as usize, state, |previous| {
                let old = previous.to_block();
                if old.has_block_entity() && old.block_entity_type != new.block_entity_type {
                    detached = self.detach_block_entity(&pos, Some(chunk));
                }
                // Direct edits skip placement callbacks. Even an empty End portal tag
                // needs a position and type in the next full chunk sent to a player.
                if new.has_block_entity() && new != &Block::MOVING_PISTON {
                    let mut pending = chunk
                        .pending_block_entities
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    if let Entry::Vacant(entry) = pending.entry(pos)
                        && self.get_live_block_entity(&pos).is_none()
                        && let Some(entity) = create_block_entity_for_state(state, pos)
                    {
                        entry.insert(block_entity_nbt(entity.as_ref()));
                        self.mark_block_entity_stored(chunk, pos);
                    }
                }
                true
            })
            .ok_or("Block outside chunk")?;
        if let Some(entity) = detached {
            self.moving_blocks.untrack(&pos);
            entity.set_removed(self);
        }
        if previous != state {
            chunk.mark_dirty(true);
            self.level
                .light_engine
                .on_block_change(pos, previous, state);
            self.register_block_change(pos, state);
        }
        Ok(())
    }

    /// Send each changed column once after this tick's block packets, including propagation
    /// across chunk borders and any work left over from earlier ticks.
    pub(super) fn send_light_changes(&self, changes: LightChanges) {
        if changes.is_empty() {
            return;
        }
        let players = self.players.load_full();
        for (pos, sections) in changes {
            let mut watchers = players
                .iter()
                .filter(|player| {
                    matches!(player.client.as_ref(), ClientPlatform::Java(_))
                        && player
                            .watched_section
                            .load()
                            .is_within_distance(pos.x, pos.y)
                        && player
                            .chunk_sender
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .is_chunk_sent(&pos)
                })
                .peekable();
            if watchers.peek().is_none() {
                continue;
            }
            let Some(chunk) = self
                .level
                .loaded_chunks
                .get(&pos)
                .map(|c| c.value().clone())
            else {
                continue;
            };
            if let Some(packet) =
                changed_light_packet(&chunk, &sections, self.dimension.has_skylight)
            {
                Self::broadcast_java_players(&packet, watchers);
            }
        }
    }

    /// Resends a single loaded chunk to all Java players currently watching it.
    ///
    /// Returns the total number of chunk sends dispatched across players.
    pub async fn resend_chunk(&self, chunk_pos: Vector2<i32>) -> usize {
        self.resend_chunks(&[chunk_pos]).await
    }

    /// Resends all loaded chunks in `chunk_positions` to Java players currently watching them.
    ///
    /// Only players who already have a chunk sent (or within their watched section distance)
    /// receive the update, so clients are never sent chunks outside their view radius.
    /// Returns the total number of chunk sends dispatched across players.
    pub async fn resend_chunks(&self, chunk_positions: &[Vector2<i32>]) -> usize {
        if let Some(resend) = PUMPKIN_CHUNK_RESEND_V1.get() {
            return resend(self, chunk_positions).await;
        }
        self.resend_chunks_host(chunk_positions).await
    }

    pub(crate) async fn resend_chunks_host(&self, chunk_positions: &[Vector2<i32>]) -> usize {
        if chunk_positions.is_empty() {
            return 0;
        }

        let chunks: Vec<SyncChunk> = chunk_positions
            .iter()
            .filter_map(|pos| {
                self.encoded_chunk_cache.remove(pos);
                let chunk = self.level.loaded_chunks.get(pos).map(|c| c.value().clone())?;
                chunk.dirty.store(true, Ordering::Relaxed);
                Some(chunk)
            })
            .collect();

        if chunks.is_empty() {
            return 0;
        }

        let players = self.players.load_full();
        let mut total_sent = 0usize;

        for player in players.iter() {
            let ClientPlatform::Java(java_client) = player.client.as_ref() else {
                continue;
            };

            let session = java_client.player.load_full();
            if !matches!(session.as_ref(), Some(current) if Arc::ptr_eq(current, player)) {
                continue;
            }
            let epoch = player.chunk_send_epoch.load(Ordering::Relaxed);
            let world = player.world();
            if !std::ptr::eq(world.as_ref(), self) {
                continue;
            }
            // The writer can run plugin handlers after the caller has suspended.
            let viewer = player.clone();
            let is_current = move || {
                let Some(client) = viewer.client.java() else {
                    return false;
                };
                !client.is_closed()
                    && matches!(client.connection_state.load(), ConnectionState::Play)
                    && client.world_transfers.is_empty()
                    && !viewer.get_entity().is_removed()
                    && Arc::ptr_eq(&viewer.world(), &world)
                    && Arc::ptr_eq(&client.player.load_full(), &session)
                    && world
                        .get_player_by_uuid(viewer.gameprofile.id)
                        .is_some_and(|current| Arc::ptr_eq(&current, &viewer))
                    && viewer.chunk_send_epoch.load(Ordering::Relaxed) == epoch
            };
            let to_send: Vec<SyncChunk> = {
                let sender = player
                    .chunk_sender
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let watched = player.watched_section.load();
                chunks
                    .iter()
                    .filter(|chunk| {
                        let pos = Vector2::new(chunk.x, chunk.z);
                        sender.is_chunk_sent(&pos) || watched.is_within_distance(pos.x, pos.y)
                    })
                    .cloned()
                    .collect()
            };

            if to_send.is_empty() || !is_current() {
                continue;
            }

            let outcome = java_client
                .send_chunks_if(&to_send, is_current.clone())
                .await;
            total_sent += outcome.sent.len();

            if !outcome.sent.is_empty() {
                let mut sender = player
                    .chunk_sender
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if is_current() {
                    for pos in outcome.sent {
                        sender.mark_sent_out_of_band(pos);
                    }
                }
            }
        }

        total_sent
    }

    /// Captures in-memory snapshots of all currently loaded chunks in `chunk_positions`.
    ///
    /// Unloaded chunks are skipped.
    #[must_use]
    pub fn snapshot_chunks(&self, chunk_positions: &[Vector2<i32>]) -> Vec<ChunkSnapshot> {
        let mut snapshots = Vec::with_capacity(chunk_positions.len());

        for pos in chunk_positions {
            let Some(chunk) = self
                .level
                .loaded_chunks
                .get(pos)
                .map(|c| c.value().clone())
            else {
                continue;
            };

            let block_sections = chunk
                .section
                .block_sections
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let biome_sections = chunk
                .section
                .biome_sections
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let random_tick_sections = chunk
                .section
                .random_tick_sections
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let randomly_ticking_mask = chunk.section.randomly_ticking_mask.load();
            let heightmap = chunk
                .heightmap
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let light = chunk
                .light_engine
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let light_populated = chunk.light_populated.load(Ordering::Relaxed);
            let pending_block_entities = chunk
                .pending_block_entities
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();

            snapshots.push(ChunkSnapshot {
                pos: *pos,
                block_sections,
                biome_sections,
                random_tick_sections,
                randomly_ticking_mask,
                heightmap,
                light,
                light_populated,
                pending_block_entities,
            });
        }

        snapshots
    }

    /// Restores previously captured [`ChunkSnapshot`]s directly into memory (hotswap).
    ///
    /// Does not perform disk I/O. When `resend` is `true`, calls [`Self::resend_chunks`]
    /// immediately so connected players see the restored chunks in real time.
    /// Creates missing chunks in memory automatically and returns the number of chunks restored.
    pub async fn restore_chunks(&self, snapshots: &[ChunkSnapshot], resend: bool) -> usize {
        self.restore_chunks_with_options(
            snapshots,
            RestoreChunksOptions {
                resend,
                load_missing: true,
                clear_block_entities: false,
                clear_non_player_entities: false,
            },
        )
        .await
    }

    /// Restores previously captured [`ChunkSnapshot`]s directly into memory (hotswap) with
    /// full control over missing-chunk creation, block-entity resets, entity cleanup, and resends.
    pub async fn restore_chunks_with_options(
        &self,
        snapshots: &[ChunkSnapshot],
        options: RestoreChunksOptions,
    ) -> usize {
        if snapshots.is_empty() {
            return 0;
        }

        let mut restored_positions = Vec::with_capacity(snapshots.len());

        for snapshot in snapshots {
            let chunk = if let Some(existing) = self
                .level
                .loaded_chunks
                .get(&snapshot.pos)
                .map(|c| c.value().clone())
            {
                *existing
                    .section
                    .block_sections
                    .write()
                    .unwrap_or_else(PoisonError::into_inner) = snapshot.block_sections.clone();
                *existing
                    .section
                    .biome_sections
                    .write()
                    .unwrap_or_else(PoisonError::into_inner) = snapshot.biome_sections.clone();
                existing.section.mark_biomes_changed();
                *existing
                    .section
                    .random_tick_sections
                    .write()
                    .unwrap_or_else(PoisonError::into_inner) =
                    snapshot.random_tick_sections.clone();

                for (word_index, word) in snapshot.randomly_ticking_mask.iter().enumerate() {
                    for bit in 0..64 {
                        let section_index = word_index * 64 + bit;
                        let ticking = (word & (1u64 << bit)) != 0;
                        existing
                            .section
                            .randomly_ticking_mask
                            .set(section_index, ticking);
                    }
                }

                *existing
                    .heightmap
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = snapshot.heightmap.clone();
                *existing
                    .light_engine
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = snapshot.light.clone();
                existing
                    .light_populated
                    .store(snapshot.light_populated, Ordering::Relaxed);
                *existing
                    .pending_block_entities
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) =
                    snapshot.pending_block_entities.clone();
                existing
                    .block_entity_snapshot_revision
                    .fetch_add(1, Ordering::Release);
                existing.dirty.store(true, Ordering::Relaxed);
                existing
            } else if options.load_missing {
                let mut section = ChunkSections::new(snapshot.block_sections.len(), self.min_y);
                section.block_sections = RwLock::new(snapshot.block_sections.clone());
                section.biome_sections = RwLock::new(snapshot.biome_sections.clone());
                section.random_tick_sections =
                    RwLock::new(snapshot.random_tick_sections.clone());
                for (word_index, word) in snapshot.randomly_ticking_mask.iter().enumerate() {
                    for bit in 0..64 {
                        let section_index = word_index * 64 + bit;
                        let ticking = (word & (1u64 << bit)) != 0;
                        section.randomly_ticking_mask.set(section_index, ticking);
                    }
                }
                let created: SyncChunk = Arc::new(ChunkData {
                    section,
                    heightmap: Mutex::new(snapshot.heightmap.clone()),
                    x: snapshot.pos.x,
                    z: snapshot.pos.y,
                    block_ticks: ChunkTickScheduler::default(),
                    fluid_ticks: ChunkTickScheduler::default(),
                    block_entity_snapshot_revision: AtomicU64::new(1),
                    pending_block_entities: Mutex::new(snapshot.pending_block_entities.clone()),
                    light_engine: Mutex::new(snapshot.light.clone()),
                    light_populated: AtomicBool::new(snapshot.light_populated),
                    status: ChunkStatus::Full,
                    blending_data: None,
                    dirty: AtomicBool::new(true),
                    inhabited_time: AtomicU64::new(0),
                    custom_data: Mutex::new(NbtCompound::new()),
                    sky_light_height_cache: std::sync::atomic::AtomicU32::new(0),
                    preserved_tags: Mutex::new(NbtCompound::new()),
                    structure_spawn_bounds: SharedArcOption::empty(),
                });
                self.level
                    .loaded_chunks
                    .insert(snapshot.pos, created.clone());
                created
            } else {
                continue;
            };

            let _ = &chunk;
            self.encoded_chunk_cache.remove(&snapshot.pos);

            if options.clear_block_entities {
                self.block_entities.remove(&snapshot.pos);
                self.ticking_block_entities.remove(&snapshot.pos);
            }

            restored_positions.push(snapshot.pos);
        }

        if options.clear_non_player_entities && !restored_positions.is_empty() {
            let chunk_set: FxHashSet<Vector2<i32>> =
                restored_positions.iter().copied().collect();
            let to_remove: Vec<_> = self
                .entities
                .load_full()
                .iter()
                .filter(|entity| {
                    entity.get_player().is_none()
                        && chunk_set.contains(&entity.get_entity().chunk_pos.load())
                })
                .cloned()
                .collect();
            for entity in to_remove {
                self.remove_entity(entity.as_ref());
            }
        }

        if options.resend && !restored_positions.is_empty() {
            let _ = self.resend_chunks(&restored_positions).await;
        }

        restored_positions.len()
    }

    /// Sends batched block updates to players watching the affected chunk sections.
    ///
    /// Automatically groups changes by chunk section and uses `CMultiBlockUpdate` (Java)
    /// when a section has multiple updates, `CBlockUpdate` for single updates, and
    /// `CUpdateBlock` for Bedrock clients. Also re-sends block entities when required.
    pub fn send_multi_block_change(&self, changes: &mut [(BlockPos, BlockStateId)]) {
        if changes.is_empty() {
            return;
        }
        let players = self.players.load_full();
        if players.is_empty() {
            return;
        }
        self.send_block_changes(&players, changes);
    }

    /// Applies each block state update in `changes` to this world and broadcasts the
    /// batched multi-block-change packets to players watching those sections.
    pub fn apply_and_send_multi_block_change(
        self: &Arc<Self>,
        changes: &mut [(BlockPos, BlockStateId)],
        flags: BlockFlags,
    ) {
        if changes.is_empty() {
            return;
        }
        for (pos, state_id) in changes.iter() {
            let _ = self.set_block_state(pos, *state_id, flags);
        }
        self.send_multi_block_change(changes);
    }
}
