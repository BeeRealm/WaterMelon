use pumpkin_util::PermissionLvl;
use pumpkin_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use pumpkin_util::text::{TextComponent, color::NamedColor};

use crate::command::argument_builder::{ArgumentBuilder, argument, command, literal};
use crate::command::argument_types::core::string::StringArgumentType;
use crate::command::context::command_context::CommandContext;
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};
use crate::entity::knockback;

fn sync_combat_rules(server: &crate::server::Server) {
    use pumpkin_inventory::anvil::AnvilScreenHandler;
    use pumpkin_inventory::enchanting::enchanting_screen_handler::EnchantingTableScreenHandler;
    let legacy = knockback::active().legacy_combat;
    let attrs = [pumpkin_data::attributes::Attributes::ATTACK_SPEED];
    for player in server.player_list() {
        // Never charge for a preview made under a different set of rules.
        let stale = {
            let current = player
                .current_screen_handler
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            let handler = current
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let screen = handler.as_any();
            screen
                .downcast_ref::<AnvilScreenHandler>()
                .is_some_and(|a| a.legacy != legacy)
                || screen
                    .downcast_ref::<EnchantingTableScreenHandler>()
                    .is_some_and(|e| e.legacy != legacy)
        };
        if stale {
            player.close_handled_screen();
        }
        player
            .living_entity
            .entity
            .refresh_dimensions_without_relocation();
        crate::entity::attributes::send_attribute_updates_for_living(
            &player.living_entity,
            attrs.to_vec(),
        );
    }
}

const DESCRIPTION: &str = "Manage real-time knockback profiles and 1.8 combat settings.";
const PERMISSION: &str = "watermelon:command.kb";

const ARG_PROFILE: &str = "profile";
const ARG_BASE: &str = "base";
const ARG_PARAM: &str = "param";
const ARG_VALUE: &str = "value";

struct ListExecutor;
struct InfoActiveExecutor;
struct InfoNamedExecutor;
struct SetExecutor;
struct CreateExecutor;
struct CreateFromBaseExecutor;
struct EditExecutor;
struct SaveExecutor;
struct ReloadExecutor;

fn format_profile(
    name: &str,
    is_active: bool,
    p: &pumpkin_config::knockback::KnockbackProfile,
) -> TextComponent {
    let badge = if is_active { " (active)" } else { "" };
    TextComponent::text(format!(
        "Knockback Profile '{name}'{badge}:\n\
         - horizontal: {}\n\
         - vertical: {} (limit: {})\n\
         - extra_horizontal: {}, extra_vertical: {}\n\
         - friction_horizontal: {}, friction_vertical: {}\n\
         - attacker_slowdown: {}\n\
         - air_vertical: {}, ignore_kb_resistance: {}\n\
         - legacy_combat: {}, disable_sweep: {}, hit_delay_ticks: {}",
        p.horizontal,
        p.vertical,
        p.vertical_limit,
        p.extra_horizontal,
        p.extra_vertical,
        p.friction_horizontal,
        p.friction_vertical,
        p.attacker_slowdown,
        p.air_vertical,
        p.ignore_kb_resistance,
        p.legacy_combat,
        p.disable_sweep,
        p.hit_delay_ticks
    ))
    .color_named(NamedColor::Green)
}

impl CommandExecutor for ListExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let active = knockback::active_name();
        let profiles = knockback::list_profiles();
        let formatted: Vec<String> = profiles
            .iter()
            .map(|name| {
                if name == &active {
                    format!("{name}*")
                } else {
                    name.clone()
                }
            })
            .collect();
        context.source.send_feedback(
            TextComponent::text(format!(
                "Knockback profiles ({}): {}",
                profiles.len(),
                formatted.join(", ")
            ))
            .color_named(NamedColor::Green),
            false,
        );
        Ok(profiles.len() as i32)
    }
}

impl CommandExecutor for InfoActiveExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let name = knockback::active_name();
        let profile = knockback::active();
        context
            .source
            .send_feedback(format_profile(&name, true, &profile), false);
        Ok(1)
    }
}

impl CommandExecutor for InfoNamedExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let name = StringArgumentType::get(context, ARG_PROFILE)?;
        let Some(profile) = knockback::get_profile(name) else {
            context.source.send_error(TextComponent::text(format!(
                "Unknown knockback profile '{name}'."
            )));
            return Ok(0);
        };
        let is_active = knockback::active_name() == name;
        context
            .source
            .send_feedback(format_profile(name, is_active, &profile), false);
        Ok(1)
    }
}

impl CommandExecutor for SetExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let name = StringArgumentType::get(context, ARG_PROFILE)?;
        match knockback::set_active(name) {
            Ok(()) => {
                sync_combat_rules(context.server());
                context.source.send_feedback(
                    TextComponent::text(format!("Active knockback profile set to '{name}'."))
                        .color_named(NamedColor::Green),
                    true,
                );
                Ok(1)
            }
            Err(err) => {
                context.source.send_error(TextComponent::text(err));
                Ok(0)
            }
        }
    }
}

impl CommandExecutor for CreateExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let name = StringArgumentType::get(context, ARG_PROFILE)?;
        match knockback::create_profile(name, None) {
            Ok(()) => {
                context.source.send_feedback(
                    TextComponent::text(format!(
                        "Created knockback profile '{name}' from active profile."
                    ))
                    .color_named(NamedColor::Green),
                    true,
                );
                Ok(1)
            }
            Err(err) => {
                context.source.send_error(TextComponent::text(err));
                Ok(0)
            }
        }
    }
}

impl CommandExecutor for CreateFromBaseExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let name = StringArgumentType::get(context, ARG_PROFILE)?;
        let base = StringArgumentType::get(context, ARG_BASE)?;
        match knockback::create_profile(name, Some(base)) {
            Ok(()) => {
                context.source.send_feedback(
                    TextComponent::text(format!(
                        "Created knockback profile '{name}' based on '{base}'."
                    ))
                    .color_named(NamedColor::Green),
                    true,
                );
                Ok(1)
            }
            Err(err) => {
                context.source.send_error(TextComponent::text(err));
                Ok(0)
            }
        }
    }
}

impl CommandExecutor for EditExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let name = StringArgumentType::get(context, ARG_PROFILE)?;
        let param = StringArgumentType::get(context, ARG_PARAM)?;
        let value = StringArgumentType::get(context, ARG_VALUE)?;
        match knockback::edit_profile(name, param, value) {
            Ok(_) => {
                if param == "legacy_combat" {
                    sync_combat_rules(context.server());
                }
                context.source.send_feedback(
                    TextComponent::text(format!(
                        "Updated '{name}.{param}' = '{value}' (run /kb save to persist)."
                    ))
                    .color_named(NamedColor::Green),
                    true,
                );
                Ok(1)
            }
            Err(err) => {
                context.source.send_error(TextComponent::text(err));
                Ok(0)
            }
        }
    }
}

impl CommandExecutor for SaveExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        match knockback::save() {
            Ok(()) => {
                context.source.send_feedback(
                    TextComponent::text("Saved knockback profiles to knockback.toml.")
                        .color_named(NamedColor::Green),
                    true,
                );
                Ok(1)
            }
            Err(err) => {
                context
                    .source
                    .send_error(TextComponent::text(format!("Failed to save: {err}")));
                Ok(0)
            }
        }
    }
}

impl CommandExecutor for ReloadExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let active = knockback::reload();
        sync_combat_rules(context.server());
        context.source.send_feedback(
            TextComponent::text(format!(
                "Reloaded knockback.toml (active profile: '{active}')."
            ))
            .color_named(NamedColor::Green),
            true,
        );
        Ok(1)
    }
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::Two),
    ));

    dispatcher.register(
        command("kb", DESCRIPTION)
            .requires(PERMISSION)
            .executes(InfoActiveExecutor)
            .then(literal("list").executes(ListExecutor))
            .then(literal("info").executes(InfoActiveExecutor).then(
                argument(ARG_PROFILE, StringArgumentType::SingleWord).executes(InfoNamedExecutor),
            ))
            .then(
                literal("set").then(
                    argument(ARG_PROFILE, StringArgumentType::SingleWord).executes(SetExecutor),
                ),
            )
            .then(
                literal("create").then(
                    argument(ARG_PROFILE, StringArgumentType::SingleWord)
                        .executes(CreateExecutor)
                        .then(
                            argument(ARG_BASE, StringArgumentType::SingleWord)
                                .executes(CreateFromBaseExecutor),
                        ),
                ),
            )
            .then(
                literal("edit").then(argument(ARG_PROFILE, StringArgumentType::SingleWord).then(
                    argument(ARG_PARAM, StringArgumentType::SingleWord).then(
                        argument(ARG_VALUE, StringArgumentType::SingleWord).executes(EditExecutor),
                    ),
                )),
            )
            .then(literal("save").executes(SaveExecutor))
            .then(literal("reload").executes(ReloadExecutor)),
    );
}
