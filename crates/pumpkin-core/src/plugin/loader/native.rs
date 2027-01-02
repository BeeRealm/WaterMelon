use std::{
    any::Any,
    mem::offset_of,
    sync::{Arc, LazyLock, OnceLock, atomic::AtomicI32},
};

use libloading::Library;
use pumpkin_util::math::vector2::Vector2;

use crate::{
    entity::{Entity, player::Player},
    net::java::JavaClient,
    plugin::{
        BoxFuture, PLUGIN_API_VERSION, PluginManager,
        loader::{PluginLoadFuture, PluginUnloadFuture},
        player::player_teleport::TeleportCause,
        timings,
    },
    server::Server,
    world::{World, portal::TeleportTransition},
};

use super::{LoaderError, Path, Plugin, PluginLoader, PluginMetadata};

pub struct NativePluginLoader;

// Compare plain integers before using Rust symbols. A matching API number alone
// cannot detect a dependency feature changing the layout of a shared field.
// Keep the length fixed for this symbol version, even when adding more checks.
type NativeLayout = [usize; 24];

#[unsafe(no_mangle)]
pub(crate) static PUMPKIN_NATIVE_LAYOUT_V1: NativeLayout = [
    size_of::<Server>(),
    offset_of!(Server, worlds),
    offset_of!(Server, plugin_manager),
    size_of::<PluginManager>(),
    offset_of!(PluginManager, handlers),
    size_of::<World>(),
    offset_of!(World, level),
    offset_of!(World, players),
    offset_of!(World, entities),
    size_of::<Entity>(),
    offset_of!(Entity, world),
    offset_of!(Entity, pos),
    size_of::<Player>(),
    offset_of!(Player, gameprofile),
    offset_of!(Player, client),
    offset_of!(Player, config),
    offset_of!(Player, watched_section),
    offset_of!(Player, chunk_sender),
    size_of::<JavaClient>(),
    offset_of!(JavaClient, config),
    offset_of!(JavaClient, player),
    size_of::<pumpkin_world::level::Level>(),
    offset_of!(pumpkin_world::level::Level, loaded_chunks),
    size_of::<pumpkin_world::chunk::ChunkData>(),
];

// Execute the network operations in the host alongside login and disconnect.
type WorldTransfer = fn(&Arc<Player>, TeleportTransition, TeleportCause) -> BoxFuture<'_, bool>;
type ChunkResend = for<'a> fn(&'a World, &'a [Vector2<i32>]) -> BoxFuture<'a, usize>;

#[unsafe(no_mangle)]
pub(crate) static PUMPKIN_WORLD_TRANSFER_V1: OnceLock<WorldTransfer> = OnceLock::new();

#[unsafe(no_mangle)]
pub(crate) static PUMPKIN_CHUNK_RESEND_V1: OnceLock<ChunkResend> = OnceLock::new();

fn resend_chunks<'a>(world: &'a World, chunks: &'a [Vector2<i32>]) -> BoxFuture<'a, usize> {
    Box::pin(world.resend_chunks_host(chunks))
}

fn transfer_player(
    player: &Arc<Player>,
    transition: TeleportTransition,
    cause: TeleportCause,
) -> BoxFuture<'_, bool> {
    Box::pin(player.teleport_world_with_vehicle(transition, cause, None))
}

impl PluginLoader for NativePluginLoader {
    fn load<'a>(&'a self, path: &'a Path) -> PluginLoadFuture<'a> {
        Box::pin(async {
            let path = path.to_owned();

            // SAFETY: Loading dynamic library from path configured by server administrator.
            let library = unsafe { Library::new(&path) }
                .map_err(|e| LoaderError::LibraryLoad(e.to_string()))?;

            // Ensure this plugin was built against a compatible Pumpkin plugin API version
            // SAFETY: `PUMPKIN_API_VERSION` is an exported `u32` constant symbol created by `#[plugin_impl]`.
            let plugin_api_version = unsafe {
                match library.get::<*const u32>(b"PUMPKIN_API_VERSION") {
                    Ok(symbol) => **symbol,
                    Err(_) => return Err(LoaderError::ApiVersionMissing),
                }
            };

            if plugin_api_version != PLUGIN_API_VERSION {
                return Err(LoaderError::ApiVersionMismatch {
                    plugin_version: plugin_api_version,
                    server_version: PLUGIN_API_VERSION,
                });
            }

            // SAFETY: API 20 exports a fixed integer array and these versioned
            // OnceLock slots. Their targets live for the life of the process.
            unsafe {
                let layout = library
                    .get::<*const NativeLayout>(b"PUMPKIN_NATIVE_LAYOUT_V1")
                    .map_err(|e| LoaderError::LibraryLoad(e.to_string()))?;
                if **layout != PUMPKIN_NATIVE_LAYOUT_V1 {
                    return Err(LoaderError::LibraryLoad(format!(
                        "Native layout mismatch, rebuild with the host toolchain and features (plugin {:?}, server {:?})",
                        **layout, PUMPKIN_NATIVE_LAYOUT_V1
                    )));
                }
                let ids = library
                    .get::<*const OnceLock<&'static AtomicI32>>(b"PUMPKIN_ENTITY_IDS_V1")
                    .map_err(|e| LoaderError::LibraryLoad(e.to_string()))?;
                let transfer = library
                    .get::<*const OnceLock<WorldTransfer>>(b"PUMPKIN_WORLD_TRANSFER_V1")
                    .map_err(|e| LoaderError::LibraryLoad(e.to_string()))?;
                let resend = library
                    .get::<*const OnceLock<ChunkResend>>(b"PUMPKIN_CHUNK_RESEND_V1")
                    .map_err(|e| LoaderError::LibraryLoad(e.to_string()))?;
                let registry = library
                    .get::<*const OnceLock<&'static timings::Registry>>(
                        b"PUMPKIN_CALLBACK_TIMINGS_V2",
                    )
                    .map_err(|e| LoaderError::LibraryLoad(e.to_string()))?;
                (**ids).get_or_init(crate::entity::entity_ids);
                (**transfer).get_or_init(|| transfer_player);
                (**resend).get_or_init(|| resend_chunks);
                (**registry).get_or_init(timings::registry);
            }

            // 2. Extract Metadata (METADATA)
            // `#[plugin_impl]` exports this as a `LazyLock`, since `PluginMetadata`
            // owns its strings and can't be built in a const.
            // SAFETY: `METADATA` is an exported `LazyLock<PluginMetadata>` symbol created by `#[plugin_impl]`.
            let metadata = unsafe {
                let metadata = library
                    .get::<*const LazyLock<PluginMetadata>>(b"METADATA")
                    .map_err(|_| LoaderError::MetadataMissing)?;
                (**metadata).clone()
            };

            // 3. Extract Plugin Factory (plugin)
            // SAFETY: `plugin` is an exported constructor function symbol with signature `fn() -> Box<dyn Plugin>` created by `#[plugin_impl]`.
            let plugin_factory = unsafe {
                library
                    .get::<fn() -> Box<dyn Plugin>>(b"plugin")
                    .map_err(|_| LoaderError::EntrypointMissing)?
            };

            Ok((
                Arc::from(plugin_factory()),
                metadata,
                Box::new(library) as Box<dyn Any + Send + Sync>,
            ))
        })
    }

    fn can_load(&self, path: &Path) -> bool {
        let ext = path.extension().unwrap_or_default();

        if cfg!(target_os = "windows") {
            ext.eq_ignore_ascii_case("dll")
        } else if cfg!(target_os = "macos") {
            ext.eq_ignore_ascii_case("dylib")
        } else {
            ext.eq_ignore_ascii_case("so")
        }
    }

    fn unload(&self, data: Box<dyn Any + Send + Sync>) -> PluginUnloadFuture<'_> {
        Box::pin(async {
            data.downcast::<Library>()
                .map_or(Err(LoaderError::InvalidLoaderData), |library| {
                    drop(library);
                    Ok(())
                })
        })
    }

    /// Windows specific issue: Windows locks DLLs, so we must indicate they cannot be unloaded.
    fn can_unload(&self) -> bool {
        !cfg!(target_os = "windows")
    }

    fn binding_language(&self, _data: &(dyn Any + Send + Sync)) -> Option<String> {
        Some("native".to_string())
    }
}
