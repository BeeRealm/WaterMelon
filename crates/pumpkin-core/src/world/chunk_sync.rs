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

use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};

use pumpkin_data::BlockStateId;
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector2::Vector2;
use pumpkin_world::chunk::palette::{BiomePalette, BlockPalette};
use pumpkin_world::chunk::{
    ChunkHeightmaps, ChunkLight, RandomTickMaskBits, RandomTickSectionCache,
};
use pumpkin_world::level::SyncChunk;
use rustc_hash::FxHashMap;

use crate::net::ClientPlatform;
use crate::world::{BlockFlags, World};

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
        if chunk_positions.is_empty() {
            return 0;
        }

        let chunks: Vec<SyncChunk> = chunk_positions
            .iter()
            .filter_map(|pos| self.level.loaded_chunks.get(pos).map(|c| c.value().clone()))
            .collect();

        if chunks.is_empty() {
            return 0;
        }

        let players = self.players.load();
        let mut total_sent = 0usize;

        for player in players.iter() {
            let ClientPlatform::Java(java_client) = player.client.as_ref() else {
                continue;
            };

            let watched = player.watched_section.load();
            let to_send: Vec<SyncChunk> = {
                let sender = player
                    .chunk_sender
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                chunks
                    .iter()
                    .filter(|chunk| {
                        let pos = Vector2::new(chunk.x, chunk.z);
                        sender.is_chunk_sent(&pos) || watched.is_within_distance(pos.x, pos.y)
                    })
                    .cloned()
                    .collect()
            };

            if to_send.is_empty() {
                continue;
            }

            let epoch = player.chunk_send_epoch.load(Ordering::Relaxed);
            let outcome = java_client.send_chunks(&to_send).await;
            total_sent += outcome.sent.len();

            if !outcome.sent.is_empty() {
                let mut sender = player
                    .chunk_sender
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if player.chunk_send_epoch.load(Ordering::Relaxed) == epoch {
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
    /// Returns the number of chunks restored in memory.
    pub async fn restore_chunks(&self, snapshots: &[ChunkSnapshot], resend: bool) -> usize {
        if snapshots.is_empty() {
            return 0;
        }

        let mut restored_positions = Vec::with_capacity(snapshots.len());

        for snapshot in snapshots {
            let Some(chunk) = self
                .level
                .loaded_chunks
                .get(&snapshot.pos)
                .map(|c| c.value().clone())
            else {
                continue;
            };

            *chunk
                .section
                .block_sections
                .write()
                .unwrap_or_else(PoisonError::into_inner) = snapshot.block_sections.clone();
            *chunk
                .section
                .biome_sections
                .write()
                .unwrap_or_else(PoisonError::into_inner) = snapshot.biome_sections.clone();
            *chunk
                .section
                .random_tick_sections
                .write()
                .unwrap_or_else(PoisonError::into_inner) = snapshot.random_tick_sections.clone();

            for (word_index, word) in snapshot.randomly_ticking_mask.iter().enumerate() {
                for bit in 0..64 {
                    let section_index = word_index * 64 + bit;
                    let ticking = (word & (1u64 << bit)) != 0;
                    chunk.section.randomly_ticking_mask.set(section_index, ticking);
                }
            }

            *chunk
                .heightmap
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = snapshot.heightmap.clone();
            *chunk
                .light_engine
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = snapshot.light.clone();
            chunk
                .light_populated
                .store(snapshot.light_populated, Ordering::Relaxed);
            *chunk
                .pending_block_entities
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = snapshot.pending_block_entities.clone();
            chunk
                .block_entity_snapshot_revision
                .fetch_add(1, Ordering::Release);
            chunk.dirty.store(true, Ordering::Relaxed);

            restored_positions.push(snapshot.pos);
        }

        if resend && !restored_positions.is_empty() {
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
        let players = self.players.load();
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
