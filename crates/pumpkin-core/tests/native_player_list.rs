//! The release script links the probe separately so the host and plugin have
//! independent copies of library statics, as they do on a running server.
use std::{error::Error, path::Path, sync::Arc};

use pumpkin_config::{AdvancedConfiguration, BasicConfiguration, TelemetryConfig};
use pumpkin_core::{data::VanillaData, server::Server, world::World};
use pumpkin_data::dimension::Dimension;
use pumpkin_util::{GameMode, math::vector3::Vector3};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the native fixture built by watermelon-build.sh"]
async fn native_snapshot_survives_host_disconnect() -> Result<(), Box<dyn Error>> {
    let probe = std::env::var("PUMPKIN_PLAYER_LIST_PROBE")?;
    let directory = tempfile::tempdir()?;
    let basic = BasicConfiguration {
        default_level_name: directory.path().to_string_lossy().into_owned(),
        allow_nether: false,
        allow_end: false,
        allow_chat_reports: false,
        ..Default::default()
    };
    let mut advanced = AdvancedConfiguration::default();
    advanced.update_checker.enabled = false;
    advanced.networking.java.online_mode = false;
    advanced.networking.bedrock.enabled = false;
    advanced.networking.bedrock.online_mode = false;
    advanced.networking.bedrock.authentication.enabled = false;
    let server = Server::new(
        basic,
        advanced,
        TelemetryConfig::default(),
        VanillaData::default(),
        vec![],
    )
    .await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let result = check_snapshot(&server, &world, Path::new(&probe)).await;
    server.shutdown().await;
    world.level.wait_for_generation_shutdown().await;
    world.level.world_portal.store(Arc::new(None));
    result
}

async fn check_snapshot(
    server: &Arc<Server>,
    world: &Arc<World>,
    probe: &Path,
) -> Result<(), Box<dyn Error>> {
    let player = server
        .spawn_simulated_player(
            world,
            "RosterProbe",
            Vector3::new(0.0, 64.0, 0.0),
            GameMode::Survival,
        )
        .await?;

    // Even on regression, keep the old allocation valid through the plugin's
    // destructor. After disconnect only this pin and the probe should own it.
    let pin = world.players.load_full();
    let old = Arc::downgrade(&pin);
    let manager = &server.plugin_manager;
    let plugin = manager.try_load_plugin(server, probe).await?;
    let disconnected = player.disconnect().await;
    let replaced = world.players.load().is_empty();
    let owners = old.strong_count();
    manager.unload_loaded(&plugin).await?;
    drop(pin);
    let released = old.upgrade().is_none();

    disconnected?;
    if !replaced {
        return Err("host did not remove the simulated player".into());
    }
    if owners != 2 {
        return Err(format!("expected two owners of the old roster, got {owners}").into());
    }
    if !released {
        return Err("the roster outlived the plugin and the safety pin".into());
    }
    Ok(())
}
