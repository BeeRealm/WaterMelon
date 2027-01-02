//! Rules shared by the Java 1.8 enchanting table and anvil.
use pumpkin_data::Enchantment;
use pumpkin_data::item::Item;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_data::tag::{self, Taggable};

// Legacy numeric IDs determine the iteration order of EnchantmentManager's Java HashMap.
const POOL: &[(usize, &Enchantment)] = &[
    (0, &Enchantment::PROTECTION),
    (1, &Enchantment::FIRE_PROTECTION),
    (2, &Enchantment::FEATHER_FALLING),
    (3, &Enchantment::BLAST_PROTECTION),
    (4, &Enchantment::PROJECTILE_PROTECTION),
    (5, &Enchantment::RESPIRATION),
    (6, &Enchantment::AQUA_AFFINITY),
    (7, &Enchantment::THORNS),
    (8, &Enchantment::DEPTH_STRIDER),
    (16, &Enchantment::SHARPNESS),
    (17, &Enchantment::SMITE),
    (18, &Enchantment::BANE_OF_ARTHROPODS),
    (19, &Enchantment::KNOCKBACK),
    (20, &Enchantment::FIRE_ASPECT),
    (21, &Enchantment::LOOTING),
    (32, &Enchantment::EFFICIENCY),
    (33, &Enchantment::SILK_TOUCH),
    (34, &Enchantment::UNBREAKING),
    (35, &Enchantment::FORTUNE),
    (48, &Enchantment::POWER),
    (49, &Enchantment::PUNCH),
    (50, &Enchantment::FLAME),
    (51, &Enchantment::INFINITY),
    (61, &Enchantment::LUCK_OF_THE_SEA),
    (62, &Enchantment::LURE),
];

pub(crate) fn anvil_cost(enchant: &Enchantment) -> Option<i32> {
    let (_, entry) = POOL.iter().find(|&&(_, entry)| entry == enchant)?;
    Some(match entry.weight {
        1 => 8,
        2 => 4,
        5 => 2,
        10 => 1,
        _ => return None,
    })
}

pub(super) fn table_item(item: &Item) -> bool {
    item == &Item::BOOK
        || item == &Item::BOW
        || item == &Item::FISHING_ROD
        || item.has_tag(&tag::Item::MINECRAFT_ENCHANTABLE_ARMOR)
        || item.has_tag(&tag::Item::MINECRAFT_SWORDS)
        || digging_tool(item)
}

fn digging_tool(item: &Item) -> bool {
    item.has_tag(&tag::Item::MINECRAFT_AXES)
        || item.has_tag(&tag::Item::MINECRAFT_PICKAXES)
        || item.has_tag(&tag::Item::MINECRAFT_SHOVELS)
}

pub(crate) fn accepts(enchant: &Enchantment, stack: &ItemStack, anvil: bool) -> bool {
    let item = stack.item;
    match enchant.registry_key {
        "sharpness" | "smite" | "bane_of_arthropods" => {
            item.has_tag(&tag::Item::MINECRAFT_SWORDS)
                || (anvil && item.has_tag(&tag::Item::MINECRAFT_AXES))
        }
        "knockback" | "fire_aspect" | "looting" => item.has_tag(&tag::Item::MINECRAFT_SWORDS),
        "efficiency" | "silk_touch" | "fortune" => {
            digging_tool(item)
                || (anvil && item == &Item::SHEARS && enchant != &Enchantment::FORTUNE)
        }
        "thorns" if !anvil => item.has_tag(&tag::Item::MINECRAFT_CHEST_ARMOR),
        "unbreaking" => stack.is_damageable(),
        _ => enchant.can_enchant(item),
    }
}

pub(crate) fn compatible(first: &Enchantment, second: &'static Enchantment) -> bool {
    // EnchantmentLootBonus excluded Silk Touch even for fishing and mob loot.
    !(second == &Enchantment::SILK_TOUCH
        && matches!(first.registry_key, "looting" | "luck_of_the_sea"))
        && first.are_compatible(second)
}

pub(super) fn candidates(stack: &ItemStack, power: i32) -> Vec<(&'static Enchantment, i32)> {
    let mut choices = Vec::new();
    for &(id, enchant) in POOL {
        if stack.item != &Item::BOOK && !accepts(enchant, stack, false) {
            continue;
        }
        for level in (1..=enchant.max_level).rev() {
            let min = enchant.min_cost.calculate(level);
            let max = match enchant.registry_key {
                "protection" => min + 20,
                "fire_protection" | "blast_protection" => min + 12,
                "feather_falling" => min + 10,
                "projectile_protection" => min + 15,
                // These classes use super.getMinCost(level) + 50 in 1.8.
                "thorns" | "knockback" | "fire_aspect" | "looting" | "efficiency"
                | "silk_touch" | "unbreaking" | "fortune" | "luck_of_the_sea" | "lure" => {
                    51 + level * 10
                }
                _ => enchant.max_cost.calculate(level),
            };
            if (min..=max).contains(&power) {
                choices.push((id, enchant, level));
                break;
            }
        }
    }
    let capacity = (choices.len() * 4).div_ceil(3).next_power_of_two().max(16);
    choices.sort_by_key(|(id, _, _)| id % capacity);
    choices
        .into_iter()
        .map(|(_, e, level)| (e, level))
        .collect()
}
