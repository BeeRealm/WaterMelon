//! Loaded only by the native player list integration test.
use std::sync::{Arc, LazyLock, OnceLock};

use pumpkin_core::plugin::{Context, PLUGIN_API_VERSION, Plugin, PluginFuture, PluginMetadata};

#[unsafe(no_mangle)]
pub static PUMPKIN_API_VERSION: u32 = PLUGIN_API_VERSION;

#[unsafe(no_mangle)]
pub static METADATA: LazyLock<PluginMetadata> = LazyLock::new(|| PluginMetadata {
    name: "player_list_probe".into(),
    version: "1".into(),
    authors: vec![],
    description: "Native player list lifetime test".into(),
    dependencies: vec![],
    permissions: vec![],
});

#[unsafe(no_mangle)]
pub fn plugin() -> Box<dyn Plugin> {
    Box::new(Probe(OnceLock::new()))
}

// Keep the exact result of load() until the host drops the plugin. Cloning the
// inner Arc would mask an unprotected guard in a separately linked library.
struct Probe(OnceLock<Box<dyn Send + Sync>>);

impl Plugin for Probe {
    fn on_load(&self, context: Arc<Context>) -> PluginFuture<'_, Result<(), String>> {
        Box::pin(async move {
            let worlds = context.server.worlds.load();
            let world = worlds.first().ok_or("missing test world")?;
            let roster = world.players.load();
            if !matches!(roster.as_slice(), [player] if player.gameprofile.name == "RosterProbe") {
                return Err("expected the simulated player in the host world".into());
            }
            self.0
                .set(Box::new(roster))
                .map_err(|_| "probe loaded twice".into())
        })
    }
}
