#[allow(clippy::wildcard_imports)]
use super::*;
use pumpkin_data::registry::Registry;
use pumpkin_nbt::{Nbt, NbtCompound, deserializer::NbtReadHelperJava, tag::NbtTag};
use pumpkin_util::version::JavaMinecraftVersion;
use std::io::Cursor;

impl PendingConnection {
    /// Send the registry snapshot and its matching tags before finishing configuration.
    pub async fn handle_known_packs(&mut self, server: &Server) {
        let (mut synced, tags) = server.synced_registries_and_tags();
        // ViaBackwards can present the backend protocol even for a 1.21.11 client.
        if server.advanced_config.networking.proxy.enabled
            || self.version.load() <= JavaMinecraftVersion::V_1_21_11
        {
            adapt_test_clocks(&mut synced);
        }
        for reg in &synced {
            self.send_packet_now(&CRegistryData::new(&reg.registry_id, &reg.registry_entries))
                .await;
        }
        self.send_packet_now(&CUpdateTags::new(&tags)).await;
        self.finish_config_sent = true;
        self.send_packet_now(&CFinishConfig).await;
    }
}

// GameTest setup runs on the server. Keep every registry ID and the renderer metadata,
// but omit clock changes from the client copy: 1.21.11 rejects `clock_time` and
// 26.4 rejects its predecessor `time_of_day`.
pub(super) fn adapt_test_clocks(registries: &mut [Registry]) {
    for registry in registries {
        let inline = match registry.registry_id.as_str() {
            "minecraft:test_environment" => false,
            "minecraft:test_instance" => true,
            _ => continue,
        };
        for entry in &mut registry.registry_entries {
            let Some(data) = &mut entry.data else {
                continue;
            };
            // Most test instances only reference a named environment. Avoid decoding those.
            if !data
                .windows(b"clock_time".len())
                .any(|s| s == b"clock_time")
            {
                continue;
            }
            let mut cursor = Cursor::new(data.as_ref());
            let Ok(mut nbt) = Nbt::read_unnamed(&mut NbtReadHelperJava::new(&mut cursor)) else {
                continue;
            };
            let environment = if inline {
                let Some(NbtTag::Compound(env)) = nbt.root_tag.child_tags.get_mut("environment")
                else {
                    continue;
                };
                env
            } else {
                &mut nbt.root_tag
            };
            if omit_clock_time(environment) {
                *data = nbt.write_unnamed().to_vec().into_boxed_slice();
            }
        }
    }
}

fn omit_clock_time(environment: &mut NbtCompound) -> bool {
    match environment.get_string("type") {
        Some("minecraft:clock_time" | "clock_time") => {
            // Vanilla's default environment is an empty all_of.
            *environment = NbtCompound::new();
            environment.put_string("type", "minecraft:all_of".into());
            environment.put_list("definitions", Vec::new());
            true
        }
        Some("minecraft:all_of" | "all_of") => {
            let Some(NbtTag::List(definitions)) = environment.child_tags.get_mut("definitions")
            else {
                return false;
            };
            let mut changed = false;
            for definition in definitions {
                if let NbtTag::Compound(child) = definition {
                    changed |= omit_clock_time(child);
                }
            }
            changed
        }
        _ => false,
    }
}
