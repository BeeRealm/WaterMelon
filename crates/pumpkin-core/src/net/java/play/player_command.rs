#[allow(clippy::wildcard_imports)]
use super::*;

impl JavaClient {
    pub fn handle_player_command(
        &self,
        player: &Arc<Player>,
        command: &SPlayerCommand,
        server: &Arc<Server>,
    ) {
        if command.entity_id != player.entity_id().into() {
            return;
        }
        if !player.has_client_loaded() {
            return;
        }
        player.update_last_action_time();

        let entity = &player.get_entity();
        match command.action {
            Action::StartSprinting => player.apply_sprint_input(server, true),
            Action::StopSprinting => player.apply_sprint_input(server, false),
            Action::LeaveBed => {
                if player.is_sleeping() {
                    player.stop_sleep_in_bed(false, true);
                }
            }

            Action::StartHorseJump => player.start_riding_jump(server, command.jump_boost.0),
            // Releasing the jump key does nothing on any rideable mob.
            Action::StopHorseJump => {}
            Action::OpenVehicleInventory => {
                player.open_vehicle_inventory();
            }
            Action::StartFlyingElytra => {
                if !player.try_to_start_fall_flying(server) {
                    entity.stop_fall_flying();
                }
            }
            // <= 1.21.5
            Action::StartSneaking => {
                let input = (player.last_input.load(Ordering::Relaxed) & !SPlayerInput::SNEAK)
                    | SPlayerInput::SNEAK;
                self.handle_player_input(player, &SPlayerInput { input }, server);
            }
            Action::StopSneaking => {
                let input = player.last_input.load(Ordering::Relaxed) & !SPlayerInput::SNEAK;
                self.handle_player_input(player, &SPlayerInput { input }, server);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::EntityBase;
    use crate::entity::ai::test_support::{java_sound_recipient, server};
    use pumpkin_data::dimension::Dimension;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn legacy_start_and_stop_sneaking_toggle_sneak_input()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = java_sound_recipient(&server, &world, "LegacySneak")?;
        let client = player.client.java().ok_or("Expected Java client")?;
        player.client_loaded.store(true, Ordering::Relaxed);
        player
            .last_input
            .store(SPlayerInput::FORWARD, Ordering::Relaxed);

        let start = SPlayerCommand {
            entity_id: VarInt(player.entity_id()),
            action: Action::StartSneaking,
            jump_boost: VarInt(0),
        };
        client.handle_player_command(&player, &start, &server);
        assert!(player.get_entity().is_sneaking());
        assert_eq!(
            player.last_input.load(Ordering::Relaxed),
            SPlayerInput::FORWARD | SPlayerInput::SNEAK
        );

        let stop = SPlayerCommand {
            entity_id: VarInt(player.entity_id()),
            action: Action::StopSneaking,
            jump_boost: VarInt(0),
        };
        client.handle_player_command(&player, &stop, &server);
        assert!(!player.get_entity().is_sneaking());
        assert_eq!(
            player.last_input.load(Ordering::Relaxed),
            SPlayerInput::FORWARD
        );

        server.shutdown().await;
        Ok(())
    }
}
