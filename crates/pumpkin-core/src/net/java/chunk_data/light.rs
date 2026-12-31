use dashmap::DashMap;
use pumpkin_protocol::codec::bit_set::BitSet;
use pumpkin_protocol::codec::var_int::VarInt;
use pumpkin_protocol::java::client::play::{CLightUpdate, LightData};
use pumpkin_protocol::ser::WritingError;
use pumpkin_util::math::vector2::Vector2;
use pumpkin_util::version::JavaMinecraftVersion;
use pumpkin_world::chunk::format::LightContainer;
use pumpkin_world::chunk::{ChunkData, ChunkLight};
use pumpkin_world::level::SyncChunk;
use pumpkin_world::lighting::runtime::ChangedLightSection;
use rustc_hash::FxBuildHasher;
use std::io::Write;

pub trait ChunkLightExt {
    fn from_chunk(chunk: &ChunkData, has_skylight: bool) -> Result<Self, WritingError>
    where
        Self: Sized;
}

impl ChunkLightExt for CLightUpdate {
    fn from_chunk(chunk: &ChunkData, has_skylight: bool) -> Result<Self, WritingError> {
        let light_data = light_data_from_chunk(chunk, has_skylight)?;
        Ok(Self {
            chunk_x: VarInt(chunk.x),
            chunk_z: VarInt(chunk.z),
            light_data,
        })
    }
}

pub fn light_data_from_chunk(
    chunk: &ChunkData,
    has_skylight: bool,
) -> Result<LightData, WritingError> {
    let occupied = occupied_sections(chunk, None, has_skylight);
    let light = chunk
        .light_engine
        .lock()
        .map_err(|_| WritingError::Message("light_engine lock poisoned".into()))?;
    Ok(light_data(&light, has_skylight, &occupied))
}

pub type LoadedChunks = DashMap<Vector2<i32>, SyncChunk, FxBuildHasher>;

/// Unlike a full chunk, an omitted layer in a light update leaves the client's copy intact.
pub(crate) fn changed_light_packet(
    chunk: &ChunkData,
    changes: &[ChangedLightSection],
    has_skylight: bool,
) -> Option<CLightUpdate> {
    let light = chunk
        .light_engine
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut sky = LayerMasks::default();
    let mut block = LayerMasks::default();
    for (index, change) in changes.iter().enumerate() {
        if has_skylight
            && change.sky
            && let Some(layer) = light.sky_light.get(index)
        {
            sky.section(index + 1, layer);
        }
        if change.block
            && let Some(layer) = light.block_light.get(index)
        {
            block.section(index + 1, layer);
        }
    }
    if sky.arrays.is_empty()
        && sky.empty_mask.count_ones() == 0
        && block.arrays.is_empty()
        && block.empty_mask.count_ones() == 0
    {
        return None;
    }
    Some(CLightUpdate::new(
        VarInt(chunk.x),
        VarInt(chunk.z),
        light_layers(sky, block),
    ))
}

// LayerLightSectionStorage allocates the 3x3x3 neighbourhood of each non-air section.
// A neighbour arriving first can allocate a dark layer before this column is enabled.
fn occupied_sections(
    chunk: &ChunkData,
    loaded: Option<&LoadedChunks>,
    has_skylight: bool,
) -> BitSet {
    let mut occupied = BitSet::default();
    if !has_skylight {
        return occupied;
    }
    let mut include = |source: &ChunkData| {
        source.section.with_blocks(|sections| {
            for (index, section) in sections.iter().enumerate() {
                if !occupied.get_bit(index) && section.non_air_block_count() != 0 {
                    occupied.set_bit(index, true);
                }
            }
        });
    };
    include(chunk);
    if let Some(loaded) = loaded {
        for dx in -1..=1 {
            for dz in -1..=1 {
                if dx == 0 && dz == 0 {
                    continue;
                }
                let pos = Vector2::new(chunk.x + dx, chunk.z + dz);
                if let Some(other) = loaded.get(&pos).map(|entry| entry.value().clone()) {
                    include(&other);
                }
            }
        }
    }
    occupied
}

/// Chunk packets can write the light arrays directly while the light engine is locked.
pub(super) fn write_chunk_light(
    chunk: &ChunkData,
    has_skylight: bool,
    loaded: Option<&LoadedChunks>,
    write: &mut impl Write,
    version: JavaMinecraftVersion,
) -> Result<(), WritingError> {
    let occupied = occupied_sections(chunk, loaded, has_skylight);
    let light = chunk
        .light_engine
        .lock()
        .map_err(|_| WritingError::Message("light_engine lock poisoned".into()))?;
    light_data::<&[u8]>(&light, has_skylight, &occupied).write(write, &version)
}

// Standalone updates own their arrays. Chunk packets borrow them for the duration of the write.
fn light_data<'a, A: From<&'a [u8]>>(
    light: &'a ChunkLight,
    has_skylight: bool,
    occupied: &BitSet,
) -> LightData<A> {
    let sky = sky_light_masks(&light.sky_light, has_skylight, occupied);
    let block = block_light_masks(&light.block_light);
    light_layers(sky, block)
}

fn light_layers<'a, A: From<&'a [u8]>>(sky: LayerMasks<'a>, block: LayerMasks<'a>) -> LightData<A> {
    LightData {
        trust_edges: true,
        sky_light_mask: sky.mask,
        block_light_mask: block.mask,
        empty_sky_light_mask: sky.empty_mask,
        empty_block_light_mask: block.empty_mask,
        sky_light_arrays: sky.arrays.into_iter().map(A::from).collect(),
        block_light_arrays: block.arrays.into_iter().map(A::from).collect(),
    }
}

/// One light layer as the packet carries it. Bit 0 is the section below the world, bit `n + 1`
/// the one above it.
#[derive(Default)]
struct LayerMasks<'a> {
    mask: BitSet,
    empty_mask: BitSet,
    arrays: Vec<&'a [u8]>,
}

impl<'a> LayerMasks<'a> {
    fn data(&mut self, bit: usize, data: &'a [u8]) {
        self.mask.set_bit(bit, true);
        self.arrays.push(data);
    }

    fn empty(&mut self, bit: usize) {
        self.empty_mask.set_bit(bit, true);
    }

    /// The client turns an empty-mask bit into `new DataLayer()`, which reads 0 everywhere, so
    /// only an all-dark section may go there (vanilla `DataLayer::isEmpty`). A uniform nonzero
    /// section needs a real array.
    fn section(&mut self, bit: usize, container: &'a LightContainer) {
        match container {
            LightContainer::Full(data) => self.data(bit, data),
            LightContainer::Empty(0) => self.empty(bit),
            LightContainer::Empty(level) => self.data(bit, filled_array(*level)),
        }
    }
}

fn filled_array(level: u8) -> &'static [u8] {
    // Each byte holds two identical four-bit light levels.
    static UNIFORM: [[u8; LightContainer::ARRAY_SIZE]; 16] = {
        let mut arrays = [[0; LightContainer::ARRAY_SIZE]; 16];
        let mut i = 0;
        while i < arrays.len() {
            arrays[i] = [i as u8 * 0x11; LightContainer::ARRAY_SIZE];
            i += 1;
        }
        arrays
    };
    &UNIFORM[usize::from(level)]
}

fn sky_light_masks<'a>(
    sky: &'a [LightContainer],
    has_skylight: bool,
    occupied: &BitSet,
) -> LayerMasks<'a> {
    let mut out = LayerMasks::default();
    if !has_skylight {
        return out;
    }
    let top = sky
        .iter()
        .rposition(|container| !matches!(container, LightContainer::Empty(15)));
    if top.is_some() {
        out.empty(0);
    }
    for (index, container) in sky.iter().enumerate() {
        // Keep the first open layer above the stored light, plus the layers touching terrain.
        if top.is_some_and(|top| index <= top + 1)
            || (index.saturating_sub(1)..=index + 1).any(|i| occupied.get_bit(i))
        {
            out.section(index + 1, container);
        }
    }
    out
}

/// Block light: the client reads absent and empty sections alike as 0.
fn block_light_masks(block: &[LightContainer]) -> LayerMasks<'_> {
    let mut out = LayerMasks::default();
    out.empty(0);
    for (index, container) in block.iter().enumerate() {
        out.section(index + 1, container);
    }
    out.empty(block.len() + 1);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(f: impl Fn(usize) -> LightContainer) -> Vec<LightContainer> {
        (0..24).map(f).collect()
    }

    #[test]
    fn light_delta_clears_only_changed_layers_and_restores_open_sky()
    -> Result<(), Box<dyn std::error::Error>> {
        use pumpkin_protocol::{ClientPacket, ServerPacket};
        let chunk = ChunkData::empty(-1, 2);
        let mut light = chunk.light_engine.lock().unwrap();
        light.sky_light = vec![LightContainer::Empty(15); 64].into_boxed_slice();
        light.block_light = vec![LightContainer::Empty(0); 64].into_boxed_slice();
        light.block_light[0] = LightContainer::Empty(9);
        drop(light);
        let mut changes = vec![ChangedLightSection::default(); 64];
        changes[63].sky = true;
        assert!(changed_light_packet(&chunk, &changes, false).is_none());
        changes[0].block = true;
        changes[2].block = true;
        let version = JavaMinecraftVersion::V_26_4;
        for sky in [true, false] {
            let packet = changed_light_packet(&chunk, &changes, sky).ok_or("missing update")?;
            let mut bytes = Vec::new();
            packet.write_packet_data(&mut bytes, &version)?;
            let mut input = bytes.as_slice();
            let update = CLightUpdate::read(&mut input, &version)?;
            assert!(input.is_empty());
            assert_eq!((update.chunk_x.0, update.chunk_z.0), (-1, 2));
            let data = update.light_data;
            assert_eq!(data.sky_light_mask.get_bit(64), sky);
            assert_eq!(data.sky_light_mask.count_ones(), u32::from(sky));
            assert_eq!(data.empty_sky_light_mask.count_ones(), 0);
            assert!(data.sky_light_arrays.iter().flatten().all(|&b| b == 0xff));
            assert_eq!(data.block_light_mask.as_u64(), 2);
            assert_eq!(data.empty_block_light_mask.as_u64(), 8);
            assert_eq!(
                data.block_light_arrays[0],
                [0x99; LightContainer::ARRAY_SIZE]
            );
        }
        Ok(())
    }

    #[test]
    fn open_sky_is_never_sent_as_empty() {
        // Dark below, a shaded surface section, then open sky.
        let sky = column(|i| match i {
            0..=3 => LightContainer::Empty(0),
            4 => LightContainer::new_filled(7),
            _ => LightContainer::Empty(15),
        });
        let masks = sky_light_masks(&sky, true, &BitSet::default());

        // Bit 0 and the four dark sections are empty; nothing above the surface is.
        assert_eq!(masks.empty_mask.as_u64(), 0b1_1111);
        // The surface section and the first open one carry arrays; the rest is left to the client.
        assert_eq!(masks.mask.as_u64(), 1 << 5 | 1 << 6);
        assert_eq!(masks.arrays.len(), 2);
        assert!(masks.arrays[1].iter().all(|&b| b == 0xFF));
        assert_eq!(masks.mask.as_u64() & masks.empty_mask.as_u64(), 0);
    }

    #[test]
    fn uniform_lit_section_below_terrain_gets_an_array() {
        let sky = column(|i| match i {
            2 => LightContainer::new_filled(3),
            _ => LightContainer::Empty(15),
        });
        let masks = sky_light_masks(&sky, true, &BitSet::default());
        assert_eq!(masks.empty_mask.as_u64(), 1);
        assert_eq!(masks.mask.as_u64(), 0b1_1110);
        assert!(masks.arrays[0].iter().all(|&b| b == 0xFF));
    }

    #[test]
    fn terrain_at_build_limit_sends_nothing_above_world() {
        let sky = column(|_| LightContainer::new_filled(15));
        let masks = sky_light_masks(&sky, true, &BitSet::default());
        assert_eq!(masks.mask.as_u64(), ((1 << 24) - 1) << 1);
        assert_eq!(masks.arrays.len(), 24);
    }

    #[test]
    fn dark_column_gets_no_lit_layer_above_world() {
        let sky = column(|_| LightContainer::Empty(0));
        let masks = sky_light_masks(&sky, true, &BitSet::default());
        assert_eq!(masks.mask.as_u64(), 0);
        assert_eq!(masks.empty_mask.as_u64(), (1 << 25) - 1);
    }

    #[test]
    fn fully_open_column_sends_no_sky() {
        let sky = column(|_| LightContainer::Empty(15));
        let masks = sky_light_masks(&sky, true, &BitSet::default());
        assert_eq!((masks.mask.as_u64(), masks.empty_mask.as_u64()), (0, 0));
        assert!(masks.arrays.is_empty());
    }

    #[test]
    fn floating_terrain_gets_explicit_sky_above_the_last_light_array()
    -> Result<(), Box<dyn std::error::Error>> {
        let chunk = ChunkData::empty(0, 0);
        chunk
            .section
            .set_block_absolute_y(5, 65, 5, pumpkin_data::Block::STONE.default_state.id);
        let mut sky = column(|_| LightContainer::Empty(15));
        sky[0] = LightContainer::new_filled(15);
        chunk.light_engine.lock().unwrap().sky_light = sky.into_boxed_slice();

        let mut bytes = Vec::new();
        let version = JavaMinecraftVersion::V_26_4;
        write_chunk_light(&chunk, true, None, &mut bytes, version)?;
        let data = LightData::read(&mut bytes.as_slice(), &version)?;
        // At min Y -64, Y 65 is packet bit 9. Neighbours can allocate bits 8 through 10 first.
        assert_eq!(data.sky_light_mask.as_u64(), 0b111 << 8 | 0b110);
        assert_eq!(data.sky_light_arrays.len(), 5);
        assert!(data.sky_light_arrays.iter().flatten().all(|&b| b == 0xff));
        let mut update = Vec::new();
        light_data_from_chunk(&chunk, true)?.write(&mut update, &version)?;
        assert_eq!(bytes, update);
        Ok(())
    }

    #[test]
    fn open_sky_next_to_diagonal_terrain_replaces_preallocated_dark_layers()
    -> Result<(), Box<dyn std::error::Error>> {
        let chunk = ChunkData::empty(0, 0);
        chunk.light_engine.lock().unwrap().sky_light =
            column(|_| LightContainer::Empty(15)).into_boxed_slice();
        let loaded = LoadedChunks::default();
        let neighbor = ChunkData::empty_sync(-1, 1);
        neighbor.section.set_block_absolute_y(
            15,
            95,
            0,
            pumpkin_data::Block::STONE.default_state.id,
        );
        loaded.insert(Vector2::new(-1, 1), neighbor);
        let version = JavaMinecraftVersion::V_26_4;
        let mut bytes = Vec::new();
        write_chunk_light(&chunk, true, Some(&loaded), &mut bytes, version)?;
        let data = LightData::read(&mut bytes.as_slice(), &version)?;
        assert_eq!(data.sky_light_mask.as_u64(), 0b111 << 9);
        assert_eq!(data.empty_sky_light_mask.as_u64(), 0);
        assert_eq!(data.sky_light_arrays.len(), 3);
        Ok(())
    }

    #[test]
    fn uniform_block_light_is_not_zeroed() {
        let block = column(|i| match i {
            1 => LightContainer::Empty(9),
            _ => LightContainer::Empty(0),
        });
        let masks = block_light_masks(&block);
        assert_eq!(masks.mask.as_u64(), 1 << 2);
        assert_eq!(masks.empty_mask.as_u64(), ((1u64 << 26) - 1) & !(1 << 2));
        assert!(masks.arrays[0].iter().all(|&b| b == 0x99));
    }

    #[test]
    fn chunk_light_matches_update_with_and_without_skylight()
    -> Result<(), Box<dyn std::error::Error>> {
        let chunk = ChunkData::empty(0, 0);
        let mut light = chunk.light_engine.lock().unwrap();
        // Dark up to the last section, which is open: its array is bit 64, in the second mask word.
        let mut sky = vec![LightContainer::Empty(0); 64];
        sky[63] = LightContainer::Empty(15);
        light.sky_light = sky.into_boxed_slice();
        light.block_light =
            vec![LightContainer::new_filled(6), LightContainer::Empty(9)].into_boxed_slice();
        drop(light);
        let version = JavaMinecraftVersion::V_26_4;
        for has_skylight in [false, true] {
            let mut bytes = Vec::new();
            write_chunk_light(&chunk, has_skylight, None, &mut bytes, version)?;
            // 26.4 bitsets are length-prefixed little-endian bytes.
            if has_skylight {
                assert!(bytes.starts_with(&[9, 0, 0, 0, 0, 0, 0, 0, 0, 1]));
            } else {
                // No sky masks or arrays, block data in sections 1 and 2.
                assert!(bytes.starts_with(&[0, 1, 0b110, 0, 1, 0b1001, 0, 2]));
            }
            let mut input = bytes.as_slice();
            let data = LightData::read(&mut input, &version)?;
            assert!(input.is_empty());
            assert_eq!(data.sky_light_mask.get_bit(64), has_skylight);
            assert_eq!(data.empty_sky_light_mask.get_bit(63), has_skylight);
            assert_eq!(data.sky_light_arrays.len(), usize::from(has_skylight));
            assert_eq!(data.block_light_arrays[0], [0x66; 2048]);
            assert_eq!(data.block_light_arrays[1], [0x99; 2048]);
            let mut update = Vec::new();
            light_data_from_chunk(&chunk, has_skylight)?.write(&mut update, &version)?;
            assert_eq!(bytes, update);
        }
        Ok(())
    }
}
