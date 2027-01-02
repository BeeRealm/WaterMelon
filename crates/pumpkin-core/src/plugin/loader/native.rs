use std::{
    any::Any,
    sync::{Arc, LazyLock, OnceLock, atomic::AtomicI32},
};

use libloading::Library;

use crate::{
    entity::player::Player,
    plugin::{
        BoxFuture, PLUGIN_API_VERSION,
        loader::{PluginLoadFuture, PluginUnloadFuture},
        player::player_teleport::TeleportCause,
        timings,
    },
    world::portal::TeleportTransition,
};

use super::{LoaderError, Path, Plugin, PluginLoader, PluginMetadata};

pub struct NativePluginLoader;

// An ArcSwap writer can only see readers registered in its own copy of the
// crate. Keep player transfers in the host alongside login and disconnect.
type WorldTransfer = fn(&Arc<Player>, TeleportTransition, TeleportCause) -> BoxFuture<'_, bool>;

#[unsafe(no_mangle)]
pub(crate) static PUMPKIN_WORLD_TRANSFER_V1: OnceLock<WorldTransfer> = OnceLock::new();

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

            // Older plugins have no allocator slot. The host counter lives for the process.
            // SAFETY: pumpkin-core exports this versioned symbol with this exact type.
            unsafe {
                if let Ok(slot) =
                    library.get::<*const OnceLock<&'static AtomicI32>>(b"PUMPKIN_ENTITY_IDS_V1")
                {
                    (**slot).get_or_init(crate::entity::entity_ids);
                }
                // SAFETY: the versioned slot stores a function in the process-lifetime host.
                if let Ok(slot) =
                    library.get::<*const OnceLock<WorldTransfer>>(b"PUMPKIN_WORLD_TRANSFER_V1")
                {
                    (**slot).get_or_init(|| transfer_player);
                }
                // The optional timing slot points to the host's process-lifetime registry.
                if let Ok(slot) = library.get::<*const OnceLock<&'static timings::Registry>>(
                    b"PUMPKIN_CALLBACK_TIMINGS_V2",
                ) {
                    (**slot).get_or_init(timings::registry);
                } else {
                    tracing::warn!(plugin = %path.display(), "Native plugin lacks timing support; command and nested callback measurements may be incomplete");
                }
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
