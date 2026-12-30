#[allow(clippy::wildcard_imports)]
use super::*;
use crate::item::{ItemBehaviour, items::bucket::EmptyBucketItem};
use pumpkin_util::version::JavaMinecraftVersion;
use pumpkin_world::clip::{ClipBlock, ClipContext, ClipFluid};

pub(super) const fn is_liquid_bucket(item: &Item) -> bool {
    item.id == Item::BUCKET.id
        || item.id == Item::WATER_BUCKET.id
        || item.id == Item::LAVA_BUCKET.id
}

pub(in crate::net::java) struct BucketClick {
    pub(super) hand: Hand,
    pub(super) item_id: u16,
    pub(super) position: BlockPos,
    pub(super) face: BlockDirection,
    pub(super) cursor_pos: Vector3<f32>,
    pub(super) sequence: i32,
    pub(super) tick: i32,
    pub(super) teleport: i32,
}

impl BucketClick {
    fn rotation(&self, player: &Player, rotation: (f32, f32)) -> Option<(f32, f32)> {
        let world = player.world();
        let trace = |(yaw, pitch), fluid| {
            let (from, to) =
                EmptyBucketItem.get_start_and_end_pos_with_rotation(player, yaw, pitch);
            world.clip(&ClipContext::new(from, to, ClipBlock::Outline, fluid))
        };
        // UseItemOn ignores fluids. Its block can be behind the source at an edge.
        if self.item_id == Item::BUCKET.id && !trace(rotation, ClipFluid::SourceOnly).is_miss {
            return None;
        }
        let cursor = self.cursor_pos;
        if ![cursor.x, cursor.y, cursor.z]
            .into_iter()
            .all(|v| (0.0..=1.0).contains(&v))
        {
            return None;
        }
        let delta = self
            .position
            .0
            .to_f64()
            .add(&cursor.to_f64())
            .sub(&player.eye_position());
        let aim = (
            -delta.x.atan2(delta.z).to_degrees() as f32,
            -delta.y.atan2(delta.horizontal_length()).to_degrees() as f32,
        );
        // Never trust a client block or face through a wall or outside normal reach.
        let hit = trace(aim, ClipFluid::None);
        (!hit.is_miss && hit.block_pos == self.position && hit.direction == self.face)
            .then_some(aim)
    }
}

pub(in crate::net::java) struct PendingBucket {
    packet: SUseItem,
    hand: Hand,
    item_id: u16,
    slot: u8,
    teleport: i32,
    tick: i32,
}

impl JavaClient {
    fn pending_bucket(&self) -> std::sync::MutexGuard<'_, Option<PendingBucket>> {
        self.pending_bucket
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn has_pending_bucket(&self) -> bool {
        self.version.load() < JavaMinecraftVersion::V_1_21 && self.pending_bucket().is_some()
    }

    pub(in crate::net::java) fn receive_item_use(
        &self,
        player: &Arc<Player>,
        packet: SUseItem,
        server: &Arc<Server>,
    ) {
        self.flush_pending_bucket(player, server);
        // Pre-1.21 UseItem has no rotation. Wait at most one tick for movement.
        if self.version.load() < JavaMinecraftVersion::V_1_21
            && player.has_client_loaded()
            && let Ok(hand) = Hand::from_packet_id(packet.hand.0)
        {
            let item = player.inventory.get_stack_in_hand(hand).item;
            if !is_liquid_bucket(item) {
                return self.handle_use_item(player, &packet, server);
            }
            *self.pending_bucket() = Some(PendingBucket {
                packet,
                hand,
                item_id: item.id,
                slot: player.inventory.get_selected_slot(),
                teleport: player.teleport_id_count.load(Ordering::Relaxed),
                tick: server.tick_count.load(Ordering::Relaxed),
            });
            return;
        }
        self.handle_use_item(player, &packet, server);
    }

    pub(crate) fn finish_bucket_tick(&self, player: &Arc<Player>, server: &Arc<Server>) {
        if self.version.load() < JavaMinecraftVersion::V_1_21
            && self
                .pending_bucket()
                .as_ref()
                .is_some_and(|pending| pending.tick != server.tick_count.load(Ordering::Relaxed))
        {
            self.flush_pending_bucket(player, server);
        }
    }

    pub(crate) fn flush_pending_bucket(&self, player: &Arc<Player>, server: &Arc<Server>) {
        if self.version.load() >= JavaMinecraftVersion::V_1_21 {
            return;
        }
        let Some(pending) = self.pending_bucket().take() else {
            return;
        };
        if self.is_closed()
            || !player.living_entity.is_alive()
            || player.teleport_id_count.load(Ordering::Relaxed) != pending.teleport
            || (pending.hand == Hand::Right && player.inventory.get_selected_slot() != pending.slot)
            || player.gamemode.load() == GameMode::Spectator
            || server
                .tick_count
                .load(Ordering::Relaxed)
                .wrapping_sub(pending.tick) as u32
                > 1
            || player.inventory.get_stack_in_hand(pending.hand).item.id != pending.item_id
        {
            self.bucket_click.store(None);
            self.update_sequence(pending.packet.sequence.0);
            return;
        }
        self.handle_use_item(player, &pending.packet, server);
    }

    pub fn handle_use_item(&self, player: &Arc<Player>, use_item: &SUseItem, server: &Arc<Server>) {
        let click = self.bucket_click.take();
        if !player.has_client_loaded() {
            return;
        }
        player.update_last_action_time();

        let inventory = player.inventory();
        let Ok(hand) = Hand::from_packet_id(use_item.hand.0) else {
            self.try_kick(&TextComponent::text("InvalidHand"));
            return;
        };
        if self.version.load() >= JavaMinecraftVersion::V_1_21
            && (!use_item.yaw.is_finite() || !use_item.pitch.is_finite())
        {
            self.try_kick(&TextComponent::text("Invalid item use rotation"));
            return;
        }
        self.update_sequence(use_item.sequence.0);

        let mut item_in_hand = inventory.get_stack_in_hand(hand);
        if item_in_hand.is_empty() {
            return;
        }

        let mut consume_event =
            crate::plugin::api::events::player::player_item_consume::PlayerItemConsumeEvent::new(
                player.clone(),
                item_in_hand.item.registry_key.to_string(),
            );
        consume_event = server.plugin_manager.fire_blocking(server, consume_event);
        if consume_event.cancelled {
            return;
        }

        crate::item::record_item_use(player, item_in_hand.item);

        let rotation = if self.version.load() >= JavaMinecraftVersion::V_1_21 {
            (use_item.yaw, use_item.pitch)
        } else {
            player.rotation()
        };
        let (use_yaw, use_pitch) = click
            .filter(|click| {
                click.hand == hand
                    && click.item_id == item_in_hand.item.id
                    && click.teleport == player.teleport_id_count.load(Ordering::Relaxed)
                    && server
                        .tick_count
                        .load(Ordering::Relaxed)
                        .wrapping_sub(click.tick) as u32
                        <= 1
                    && (use_item.sequence.0 == click.sequence.wrapping_add(1)
                        || (use_item.sequence.0 == 0 && click.sequence == 0))
            })
            .and_then(|click| click.rotation(player, rotation))
            .unwrap_or(rotation);
        let hit = player.world().clip(&ClipContext::new(
            player.eye_position(),
            player
                .eye_position()
                .add(&(Vector3::rotation_vector(f64::from(use_pitch), f64::from(use_yaw)) * 4.5)),
            ClipBlock::Outline,
            ClipFluid::None,
        ));

        let event = if hit.is_miss {
            PlayerInteractEvent::new(
                player,
                InteractAction::RightClickAir,
                &Block::AIR,
                None,
                None,
                hand,
            )
        } else {
            let hit_pos = hit.block_pos;
            PlayerInteractEvent::new(
                player,
                InteractAction::RightClickBlock,
                player.world().get_block(&hit_pos),
                Some(hit_pos),
                Some(hit.direction),
                hand,
            )
        };
        let stack_for_use = item_in_hand.clone();
        Self::prepare_hand_item_for_use(server, player, hand, &mut item_in_hand);

        send_cancellable_blocking! {{
            server;
            event;
            'after: {
                server
                    .item_registry
                    .on_use_with_rotation(&stack_for_use, player, use_yaw, use_pitch, hand);
            }
        }}
    }

    fn prepare_hand_item_for_use(
        server: &Arc<Server>,
        player: &Arc<Player>,
        hand: Hand,
        held: &mut ItemStack,
    ) {
        let inventory = player.inventory();

        let group = held
            .get_use_cooldown()
            .and_then(|c| c.cooldown_group.clone())
            .unwrap_or_else(|| held.item.registry_key.to_string());
        if player.is_on_cooldown(&group) {
            return;
        }

        let sword_blocking = server.advanced_config.pvp.sword_blocking
            && pumpkin_data::tag::Taggable::has_tag(
                held.item,
                &pumpkin_data::tag::Item::MINECRAFT_SWORDS,
            );
        if sword_blocking {
            let max_use = held.get_max_use_time().max(72_000);
            player
                .living_entity
                .set_active_hand(hand, held.clone(), max_use);
            return;
        }

        if held.get_data_component::<ConsumableImpl>().is_some()
            || held.get_data_component::<BlocksAttacksImpl>().is_some()
            || held
                .get_data_component::<pumpkin_data::data_component_impl::KineticWeaponImpl>()
                .is_some()
        {
            // If its food we want to make sure we can actually consume it
            if let Some(food) = held.get_data_component::<FoodImpl>() {
                if player.can_eat(food.can_always_eat) {
                    player.living_entity.set_active_hand(
                        hand,
                        held.clone(),
                        held.get_max_use_time(),
                    );
                }
            } else {
                player
                    .living_entity
                    .set_active_hand(hand, held.clone(), held.get_max_use_time());
            }
        }
        let equipment_slot = held
            .get_data_component::<EquippableImpl>()
            .filter(|equippable| {
                equippable.swappable
                    && (equippable.slot.slot_type()
                        == pumpkin_data::data_component_impl::EquipmentType::HumanoidArmor
                        || matches!(equippable.slot, EquipmentSlot::OffHand(_)))
                    && equippable.allowed_entities.as_ref().is_none_or(|allowed| {
                        allowed.contains(&pumpkin_data::entity::EntityType::PLAYER)
                    })
            })
            .map(|equippable| equippable.slot.clone());
        if let Some(slot) = equipment_slot {
            // The equipment lock has to be released before touching the hand again:
            // the off hand lives in the same map, so holding it here would deadlock.
            let current_equipped = inventory
                .entity_equipment
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&slot);
            let gamemode = player.gamemode.load();
            if (current_equipped.has_prevent_armor_change() && gamemode != GameMode::Creative)
                || current_equipped.are_items_and_components_equal(held)
            {
                return;
            }

            let equipped = if held.item_count <= 1 {
                let swapped_to_eq = if gamemode == GameMode::Creative {
                    held.clone()
                } else {
                    held.copy_with_count(1)
                };
                if gamemode != GameMode::Creative || !current_equipped.is_empty() {
                    *held = current_equipped;
                }
                swapped_to_eq
            } else {
                let swapped_to_eq = held.copy_with_count(1);
                held.decrement_unless_creative(gamemode, 1);
                if !current_equipped.is_empty() {
                    inventory.offer(current_equipped, false, player.as_ref());
                }
                swapped_to_eq
            };

            player.enqueue_equipment_change(&slot, &equipped);
            inventory
                .entity_equipment
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .put(&slot, equipped);
            inventory.set_stack_in_hand(hand, held.clone());
            player
                .player_screen_handler
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .send_content_updates();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::{ai::test_support, player::InboundPacket};
    use crate::plugin::server::packet::monotonic_nanos_now;
    use pumpkin_data::{dimension::Dimension, packet::CURRENT_MC_VERSION};
    use pumpkin_protocol::{ClientPacket, RawPacket};
    use pumpkin_world::chunk::ChunkData;

    fn packet<T: ClientPacket>(value: &T) -> Result<InboundPacket, Box<dyn std::error::Error>> {
        let mut data = Vec::new();
        value.write_packet_data(&mut data, &CURRENT_MC_VERSION)?;
        Ok(InboundPacket::new(
            RawPacket {
                id: T::to_id(CURRENT_MC_VERSION),
                payload: data.into(),
            },
            monotonic_nanos_now(),
        ))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dropping_food_updates_the_hotbar_and_stops_consumption()
    -> Result<(), Box<dyn std::error::Error>> {
        use pumpkin_data::packet::clientbound::play::CONTAINER_SET_SLOT;
        use pumpkin_protocol::{
            codec::item_stack_seralizer::ItemStackSerializer, java::client::play::CKeepAlive,
            java::packet_decoder::TCPNetworkDecoder, ser::NetworkReadExt,
        };

        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, peer) = test_support::java_sound_recipient(&server, &world, "FoodDrop")?;
        player.set_client_loaded(true);
        player.get_entity().set_pos(Vector3::new(4.5, 64.0, 4.5));
        player.hunger_manager.level.store(10);
        let client = player.client.java().ok_or("expected Java client")?;
        let mut decoder = TCPNetworkDecoder::new(tokio::io::BufReader::new(peer));
        player
            .inventory
            .set_held_item(ItemStack::new(2, &Item::BEEF));
        player
            .screen_handler_sync_handler
            .store_player(player.clone());
        player.on_screen_handler_opened(&player.player_screen_handler);
        assert!(client.try_send_packet(&CKeepAlive::new(1)));
        test_support::read_java_packets_through_marker(&mut decoder, CURRENT_MC_VERSION, 1).await?;

        let use_food = SUseItem {
            hand: VarInt(Hand::Right.packet_id().into()),
            sequence: VarInt(1),
            yaw: 0.0,
            pitch: 0.0,
        };
        let drop_action = |status: Status| SPlayerAction {
            status: VarInt(status as i32),
            position: BlockPos::new(0, 0, 0),
            face: 0,
            sequence: VarInt(0),
        };
        player.inbound_packets.push(packet(&use_food)?);
        player
            .inbound_packets
            .push(packet(&drop_action(Status::DropItem))?);
        player.process_inbound_packets();
        let living = &player.living_entity;
        living.tick(player.as_ref(), &server);
        assert!(living.item_use_time.load(Ordering::Relaxed) > 0);
        assert_eq!(player.inventory.held_item().item_count, 1);
        assert!(client.try_send_packet(&CKeepAlive::new(2)));
        let packets =
            test_support::read_java_packets_through_marker(&mut decoder, CURRENT_MC_VERSION, 2)
                .await?;
        let mut slot = packets
            .iter()
            .find(|p| p.id == CONTAINER_SET_SLOT.0)
            .ok_or("missing hotbar update after drop")?
            .payload
            .as_ref();
        assert_eq!(slot.get_container_id(&CURRENT_MC_VERSION)?.0, 0);
        let _revision = slot.get_var_int()?;
        assert_eq!(slot.get_i16_be()?, 36);
        let remaining =
            ItemStackSerializer::read_with_version(&mut slot, &CURRENT_MC_VERSION)?.to_stack();
        assert_eq!((remaining.item, remaining.item_count), (&Item::BEEF, 1));

        living.item_use_time.store(1, Ordering::Relaxed);
        player
            .inbound_packets
            .push(packet(&drop_action(Status::DropItemStack))?);
        player.inbound_packets.push(packet(&use_food)?);
        player.process_inbound_packets();
        assert_eq!(living.item_use_time.load(Ordering::Relaxed), 0);
        living.tick(player.as_ref(), &server);
        assert_eq!(player.hunger_manager.level.load(), 10);
        assert_eq!(player.inventory.held_item().item, &Item::AIR);
        world.level.shutdown().await;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn food_use_requires_a_nonempty_matching_hand() -> Result<(), Box<dyn std::error::Error>>
    {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = test_support::java_sound_recipient(&server, &world, "FoodUse")?;
        player.set_client_loaded(true);
        player.get_entity().set_pos(Vector3::new(4.5, 64.0, 4.5));
        let client = player.client.java().ok_or("expected Java client")?;
        let living = &player.living_entity;
        for hand in [Hand::Right, Hand::Left] {
            player.hunger_manager.level.store(10);
            let use_food = SUseItem {
                hand: VarInt(hand.packet_id().into()),
                sequence: VarInt(1),
                yaw: 0.0,
                pitch: 0.0,
            };
            let food = ItemStack::new(1, &Item::BEEF);
            player
                .inventory
                .set_stack_in_hand(hand, food.copy_with_count(0));
            client.handle_use_item(&player, &use_food, &server);
            assert_eq!(living.item_use_time.load(Ordering::Relaxed), 0);

            // A menu action can empty the hand on the last tick without a drop packet.
            living.set_active_hand(hand, food.clone(), 1);
            living.tick(player.as_ref(), &server);
            assert_eq!(player.hunger_manager.level.load(), 10);
            assert!(player.inventory.get_stack_in_hand(hand).is_empty());

            player.inventory.set_stack_in_hand(hand, food.clone());
            client.handle_use_item(&player, &use_food, &server);
            assert!(living.item_use_time.load(Ordering::Relaxed) > 0);
            player
                .inventory
                .set_stack_in_hand(hand, ItemStack::new(1, &Item::DIAMOND));
            living.tick(player.as_ref(), &server);
            assert_eq!(living.item_use_time.load(Ordering::Relaxed), 0);
            assert_eq!(player.hunger_manager.level.load(), 10);
            assert_eq!(
                player.inventory.get_stack_in_hand(hand).item,
                &Item::DIAMOND
            );

            player.inventory.set_stack_in_hand(hand, food);
            client.handle_use_item(&player, &use_food, &server);
            assert!(living.item_use_time.load(Ordering::Relaxed) > 0);
            if hand == Hand::Left {
                player
                    .inventory
                    .set_held_item(ItemStack::new(1, &Item::BEEF));
                player.drop_held_item(false);
                assert!(living.item_use_time.load(Ordering::Relaxed) > 0);
            }
            living.item_use_time.store(1, Ordering::Relaxed);
            living.tick(player.as_ref(), &server);
            assert!(player.hunger_manager.level.load() > 10);
            assert!(player.inventory.get_stack_in_hand(hand).is_empty());
        }

        let potion = ItemStack::new(1, &Item::POTION);
        for (mode, expected) in [
            (GameMode::Survival, &Item::GLASS_BOTTLE),
            (GameMode::Creative, &Item::POTION),
        ] {
            player.gamemode.store(mode);
            player.inventory.set_held_item(potion.clone());
            living.set_active_hand(Hand::Right, potion.clone(), 1);
            living.tick(player.as_ref(), &server);
            assert_eq!(player.inventory.held_item().item, expected);
        }
        world.level.shutdown().await;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn bucket_flick_uses_visible_face_but_pickup_stops_at_source()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let wall = BlockPos::new(4, 65, 7);
        world
            .level
            .loaded_chunks
            .insert(wall.chunk_position(), ChunkData::empty_sync(0, 0));
        world.set_block_state(&wall, Block::STONE.default_state.id, BlockFlags::empty());
        let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Bucket")?;
        player.set_client_loaded(true);
        player.permission_lvl.store(PermissionLvl::Four);
        player.get_entity().set_pos(Vector3::new(4.5, 64.0, 4.5));
        let client = player.client.java().ok_or("expected Java client")?;
        let hand = Hand::Left;
        player
            .inventory
            .set_stack_in_hand(hand, ItemStack::new(1, &Item::LAVA_BUCKET));
        let click = |sequence| SUseItemOn {
            hand: VarInt(hand.packet_id().into()),
            position: wall,
            face: VarInt(BlockDirection::North.to_index().into()),
            cursor_pos: Vector3::new(0.95, 0.62, 0.0),
            inside_block: false,
            is_against_world_border: false,
            sequence: VarInt(sequence),
        };
        let use_item = |sequence, pitch| SUseItem {
            hand: VarInt(hand.packet_id().into()),
            sequence: VarInt(sequence),
            yaw: 0.0,
            pitch,
        };
        client.handle_use_item_on(&player, &click(1), &server)?;
        client.handle_use_item(&player, &use_item(2, -80.0), &server);
        let source = wall.add(0, 0, -1);
        assert_eq!(world.get_block(&source), &Block::LAVA);
        assert_eq!(player.inventory.get_stack_in_hand(hand).item, &Item::BUCKET);

        client.version.store(JavaMinecraftVersion::V_1_20_5);
        // The old rotation hits stone, so a miss-only fallback cannot mask stale aim.
        world.set_block_state(
            &wall.add(-2, 0, -3),
            Block::STONE.default_state.id,
            BlockFlags::empty(),
        );
        player.get_entity().set_rotation(90.0, 0.0);
        player.inbound_packets.push(packet(&click(3))?);
        player.inbound_packets.push(packet(&use_item(4, 0.0))?);
        player.process_inbound_packets();
        assert_eq!(world.get_block(&source), &Block::LAVA);
        server.update_tick_times(1);
        player.inbound_packets.push(packet(&SPlayerRotation {
            yaw: 0.0,
            pitch: 0.0,
            ground: true,
            horizontal_collision: false,
        })?);
        player.process_inbound_packets();
        assert_eq!(world.get_block(&source), &Block::AIR);
        assert_eq!(
            player.inventory.get_stack_in_hand(hand).item,
            &Item::LAVA_BUCKET
        );
        // No movement packet at all: use the last accepted look on the following tick.
        player.inbound_packets.push(packet(&use_item(5, -80.0))?);
        player.process_inbound_packets();
        assert_eq!(world.get_block(&source), &Block::AIR);
        server.update_tick_times(1);
        player.process_inbound_packets();
        assert_eq!(world.get_block(&source), &Block::LAVA);
        world.level.shutdown().await;
        Ok(())
    }
}
