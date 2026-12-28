//! Runtime knockback profile manager for hot-swapping profiles without restarts.

use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use pumpkin_config::knockback::{KnockbackConfig, KnockbackProfile};

struct KnockbackState {
    dir: PathBuf,
    config: KnockbackConfig,
    active_cache: KnockbackProfile,
}

impl KnockbackState {
    fn new(dir: PathBuf, config: KnockbackConfig) -> Self {
        let active_cache = config.active();
        Self {
            dir,
            config,
            active_cache,
        }
    }

    fn refresh_cache(&mut self) {
        self.active_cache = self.config.active();
    }
}

static STATE: OnceLock<RwLock<KnockbackState>> = OnceLock::new();

fn state() -> &'static RwLock<KnockbackState> {
    STATE.get_or_init(|| {
        let dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        RwLock::new(KnockbackState::new(dir, KnockbackConfig::default()))
    })
}

/// Loads `knockback.toml` from `dir` and initializes the runtime knockback store.
pub fn init(dir: &Path) {
    let config = KnockbackConfig::load_from_dir(dir);
    let new_state = KnockbackState::new(dir.to_path_buf(), config);
    if let Some(lock) = STATE.get() {
        let mut guard = lock
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = new_state;
    } else {
        let _ = STATE.set(RwLock::new(new_state));
    }
}

/// Returns a snapshot of the currently active knockback profile.
#[must_use]
pub fn active() -> KnockbackProfile {
    state()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .active_cache
        .clone()
}

/// Returns the name of the currently active knockback profile.
#[must_use]
pub fn active_name() -> String {
    state()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .config
        .active_profile
        .clone()
}

/// Returns all configured profile names in sorted order.
#[must_use]
pub fn list_profiles() -> Vec<String> {
    state()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .config
        .profiles
        .keys()
        .cloned()
        .collect()
}

/// Returns a copy of a named profile if it exists.
#[must_use]
pub fn get_profile(name: &str) -> Option<KnockbackProfile> {
    state()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .config
        .profiles
        .get(name)
        .cloned()
}

/// Switches the active profile immediately in memory.
pub fn set_active(name: &str) -> Result<(), String> {
    let mut guard = state()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !guard.config.profiles.contains_key(name) {
        return Err(format!("Unknown knockback profile '{name}'."));
    }
    guard.config.active_profile = name.to_string();
    guard.refresh_cache();
    Ok(())
}

/// Creates a new profile, cloning from `base` if provided or from the active profile.
pub fn create_profile(name: &str, base: Option<&str>) -> Result<(), String> {
    let mut guard = state()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if guard.config.profiles.contains_key(name) {
        return Err(format!("Profile '{name}' already exists."));
    }
    let template = match base {
        Some(base_name) => guard
            .config
            .profiles
            .get(base_name)
            .cloned()
            .ok_or_else(|| format!("Base profile '{base_name}' not found."))?,
        None => guard.active_cache.clone(),
    };
    guard.config.profiles.insert(name.to_string(), template);
    Ok(())
}

/// Edits a single parameter of a named profile live in memory.
pub fn edit_profile(name: &str, param: &str, value: &str) -> Result<KnockbackProfile, String> {
    let mut guard = state()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let profile = guard
        .config
        .profiles
        .get_mut(name)
        .ok_or_else(|| format!("Unknown knockback profile '{name}'."))?;

    let parse_f64 = |v: &str| -> Result<f64, String> {
        v.parse::<f64>()
            .map_err(|_| format!("Invalid number '{v}' for '{param}'."))
    };
    let parse_bool = |v: &str| -> Result<bool, String> {
        v.parse::<bool>()
            .map_err(|_| format!("Invalid boolean '{v}' for '{param}' (expected true/false)."))
    };

    match param {
        "horizontal" => profile.horizontal = parse_f64(value)?,
        "vertical" => profile.vertical = parse_f64(value)?,
        "vertical_limit" => profile.vertical_limit = parse_f64(value)?,
        "extra_horizontal" => profile.extra_horizontal = parse_f64(value)?,
        "extra_vertical" => profile.extra_vertical = parse_f64(value)?,
        "friction_horizontal" => {
            let v = parse_f64(value)?;
            if v.abs() < f64::EPSILON {
                return Err("friction_horizontal cannot be 0.".to_string());
            }
            profile.friction_horizontal = v;
        }
        "friction_vertical" => {
            let v = parse_f64(value)?;
            if v.abs() < f64::EPSILON {
                return Err("friction_vertical cannot be 0.".to_string());
            }
            profile.friction_vertical = v;
        }
        "attacker_slowdown" => profile.attacker_slowdown = parse_f64(value)?,
        "air_vertical" => profile.air_vertical = parse_bool(value)?,
        "ignore_kb_resistance" => profile.ignore_kb_resistance = parse_bool(value)?,
        "legacy_combat" => profile.legacy_combat = parse_bool(value)?,
        "disable_sweep" => profile.disable_sweep = parse_bool(value)?,
        "hit_delay_ticks" => {
            profile.hit_delay_ticks = value
                .parse::<u32>()
                .map_err(|_| format!("Invalid integer '{value}' for 'hit_delay_ticks'."))?;
        }
        _ => {
            return Err(format!(
                "Unknown parameter '{param}'. Valid: horizontal, vertical, vertical_limit, extra_horizontal, extra_vertical, friction_horizontal, friction_vertical, attacker_slowdown, air_vertical, ignore_kb_resistance, legacy_combat, disable_sweep, hit_delay_ticks."
            ));
        }
    }

    let updated = profile.clone();
    if guard.config.active_profile == name {
        guard.refresh_cache();
    }
    Ok(updated)
}

/// Saves the current in-memory knockback profiles to `knockback.toml`.
pub fn save() -> Result<(), String> {
    let guard = state()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.config.save_to_dir(&guard.dir)
}

/// Reloads `knockback.toml` from disk into memory.
pub fn reload() -> String {
    let mut guard = state()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let config = KnockbackConfig::load_from_dir(&guard.dir);
    let active_name = config.active_profile.clone();
    guard.config = config;
    guard.refresh_cache();
    active_name
}
