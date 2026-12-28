//! Knockback profile and 1.8 legacy combat configuration.
//!
//! Stored separately in `knockback.toml` so changes can be reloaded and saved
//! at runtime without touching `config.toml` or restarting the server.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use tracing::{info, warn};

/// Default filename used to persist knockback profiles in the server directory.
pub const KNOCKBACK_CONFIG_FILE: &str = "knockback.toml";

/// Tuning parameters for a single knockback and combat profile.
#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct KnockbackProfile {
    /// Horizontal knockback base strength (vanilla: `0.4`).
    pub horizontal: f64,
    /// Vertical knockback base strength (vanilla: `0.4`).
    pub vertical: f64,
    /// Maximum vertical velocity applied by knockback when on ground or `air_vertical` is enabled.
    pub vertical_limit: f64,
    /// Extra horizontal knockback strength applied per sprint/enchant level (vanilla: `0.5`).
    pub extra_horizontal: f64,
    /// Extra vertical knockback applied on sprint/enchant hits (vanilla: `0.1`).
    pub extra_vertical: f64,
    /// Divisor applied to the victim's existing horizontal velocity before adding knockback (vanilla: `2.0`).
    pub friction_horizontal: f64,
    /// Divisor applied to the victim's existing vertical velocity before adding knockback (vanilla: `2.0`).
    pub friction_vertical: f64,
    /// Horizontal velocity multiplier applied to the attacker on hit (vanilla: `0.6`).
    pub attacker_slowdown: f64,
    /// Whether vertical knockback is applied even when the victim is airborne (classic 1.8 feel).
    pub air_vertical: bool,
    /// Whether to ignore armor/entity knockback resistance (classic 1.8 feel).
    pub ignore_kb_resistance: bool,
    /// Enables 1.8-style spam-click combat (disables 1.9+ attack cooldown penalty).
    pub legacy_combat: bool,
    /// Disables 1.9+ sword sweeping attacks.
    pub disable_sweep: bool,
    /// Invulnerability ticks between full-damage hits (vanilla: `10`, combo: `2`–`4`).
    pub hit_delay_ticks: u32,
}

impl Default for KnockbackProfile {
    fn default() -> Self {
        Self::vanilla()
    }
}

impl KnockbackProfile {
    /// Standard modern vanilla knockback and combat behavior.
    #[must_use]
    pub const fn vanilla() -> Self {
        Self {
            horizontal: 0.4,
            vertical: 0.4,
            vertical_limit: 0.4,
            extra_horizontal: 0.5,
            extra_vertical: 0.1,
            friction_horizontal: 2.0,
            friction_vertical: 2.0,
            attacker_slowdown: 0.6,
            air_vertical: false,
            ignore_kb_resistance: false,
            legacy_combat: false,
            disable_sweep: false,
            hit_delay_ticks: 10,
        }
    }

    /// Classic 1.8 `BedWars` preset (crisp horizontal trades, low vertical pop).
    #[must_use]
    pub const fn bedwars() -> Self {
        Self {
            horizontal: 0.42,
            vertical: 0.36,
            vertical_limit: 0.40,
            extra_horizontal: 0.48,
            extra_vertical: 0.08,
            friction_horizontal: 2.0,
            friction_vertical: 2.0,
            attacker_slowdown: 0.6,
            air_vertical: true,
            ignore_kb_resistance: true,
            legacy_combat: true,
            disable_sweep: true,
            hit_delay_ticks: 10,
        }
    }

    /// Classic 1.8 `SkyWars` preset (slightly punchier knockback for void fights).
    #[must_use]
    pub const fn skywars() -> Self {
        Self {
            horizontal: 0.45,
            vertical: 0.38,
            vertical_limit: 0.42,
            extra_horizontal: 0.52,
            extra_vertical: 0.10,
            friction_horizontal: 2.0,
            friction_vertical: 2.0,
            attacker_slowdown: 0.6,
            air_vertical: true,
            ignore_kb_resistance: true,
            legacy_combat: true,
            disable_sweep: true,
            hit_delay_ticks: 10,
        }
    }

    /// Classic 1.8 Sumo preset (strong horizontal KB, controlled vertical height).
    #[must_use]
    pub const fn sumo() -> Self {
        Self {
            horizontal: 0.48,
            vertical: 0.34,
            vertical_limit: 0.36,
            extra_horizontal: 0.55,
            extra_vertical: 0.06,
            friction_horizontal: 2.0,
            friction_vertical: 2.0,
            attacker_slowdown: 0.6,
            air_vertical: true,
            ignore_kb_resistance: true,
            legacy_combat: true,
            disable_sweep: true,
            hit_delay_ticks: 10,
        }
    }

    /// Classic 1.8 Combo preset (low hit delay, floating juggles).
    #[must_use]
    pub const fn combo() -> Self {
        Self {
            horizontal: 0.36,
            vertical: 0.42,
            vertical_limit: 0.44,
            extra_horizontal: 0.42,
            extra_vertical: 0.12,
            friction_horizontal: 2.0,
            friction_vertical: 2.0,
            attacker_slowdown: 0.6,
            air_vertical: true,
            ignore_kb_resistance: true,
            legacy_combat: true,
            disable_sweep: true,
            hit_delay_ticks: 2,
        }
    }
}

/// Collection of named knockback profiles and the currently active profile name.
#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(default)]
pub struct KnockbackConfig {
    /// Name of the profile currently applied to combat and knockback.
    pub active_profile: String,
    /// Map of profile name to its knockback/combat settings.
    pub profiles: BTreeMap<String, KnockbackProfile>,
}

impl Default for KnockbackConfig {
    fn default() -> Self {
        let mut profiles = BTreeMap::new();
        profiles.insert("vanilla".to_string(), KnockbackProfile::vanilla());
        profiles.insert("bedwars".to_string(), KnockbackProfile::bedwars());
        profiles.insert("skywars".to_string(), KnockbackProfile::skywars());
        profiles.insert("sumo".to_string(), KnockbackProfile::sumo());
        profiles.insert("combo".to_string(), KnockbackProfile::combo());
        Self {
            active_profile: "vanilla".to_string(),
            profiles,
        }
    }
}

impl KnockbackConfig {
    /// Returns the currently active profile, falling back to `vanilla` if missing.
    #[must_use]
    pub fn active(&self) -> KnockbackProfile {
        self.profiles
            .get(&self.active_profile)
            .cloned()
            .unwrap_or_else(KnockbackProfile::vanilla)
    }

    /// Loads `knockback.toml` from `dir`, writing defaults if it does not exist.
    #[must_use]
    pub fn load_from_dir(dir: &Path) -> Self {
        let path = dir.join(KNOCKBACK_CONFIG_FILE);
        if !path.exists() {
            let cfg = Self::default();
            if let Err(err) = cfg.save_to_dir(dir) {
                warn!("Failed to write default {KNOCKBACK_CONFIG_FILE}: {err}");
            } else {
                info!(
                    "Created default {KNOCKBACK_CONFIG_FILE} with presets: vanilla, bedwars, skywars, sumo, combo"
                );
            }
            return cfg;
        }
        match fs::read_to_string(&path) {
            Ok(content) => match toml::from_str::<Self>(&content) {
                Ok(mut cfg) => {
                    if cfg.profiles.is_empty() {
                        cfg = Self::default();
                    }
                    if !cfg.profiles.contains_key(&cfg.active_profile) {
                        warn!(
                            "Active knockback profile '{}' not found in {KNOCKBACK_CONFIG_FILE}; falling back to 'vanilla'",
                            cfg.active_profile
                        );
                        cfg.active_profile = cfg
                            .profiles
                            .keys()
                            .next()
                            .cloned()
                            .unwrap_or_else(|| "vanilla".to_string());
                    }
                    cfg
                }
                Err(err) => {
                    warn!("Failed to parse {KNOCKBACK_CONFIG_FILE}: {err}; using defaults");
                    Self::default()
                }
            },
            Err(err) => {
                warn!("Failed to read {KNOCKBACK_CONFIG_FILE}: {err}; using defaults");
                Self::default()
            }
        }
    }

    /// Persists the configuration to `knockback.toml` inside `dir`.
    ///
    /// # Errors
    /// Returns an error string if serialization or writing fails.
    pub fn save_to_dir(&self, dir: &Path) -> Result<(), String> {
        let path = dir.join(KNOCKBACK_CONFIG_FILE);
        let content = toml::to_string_pretty(self).map_err(|err| err.to_string())?;
        fs::write(&path, content).map_err(|err| err.to_string())
    }
}
