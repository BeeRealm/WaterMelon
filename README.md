<div align="center">

<img src="./assets/default_icon.png" alt="WaterMelon" width="64" height="64" />

# WaterMelon

[![License: GPL](https://img.shields.io/badge/License-GPLv3-yellow.svg)](https://opensource.org/licenses/gpl-3-0)

</div>

**WaterMelon** is a Minecraft server written in Rust, maintained by **BeeRealm** as a **soft fork** of [Pumpkin](https://github.com/Pumpkin-MC/Pumpkin).

Internal crate names, module paths, and APIs are intentionally kept identical to upstream so changes from `Pumpkin-MC/Pumpkin` can be merged cleanly.

## Syncing from Upstream

```sh
git remote add upstream https://github.com/Pumpkin-MC/Pumpkin.git   # once
git fetch upstream
git merge upstream/master
```

## Goals

- **Performance**: Leveraging multi-threading for maximum speed and efficiency.
- **Compatibility**: Supports the latest Java & Bedrock Minecraft server versions while adhering to vanilla game mechanics.
- **Security**: Prioritizes security by preventing known security exploits.
- **Flexibility**: Highly configurable, with the ability to disable unnecessary features.
- **Extensibility**: Provides a foundation for plugin development.

## License & Attribution

* **WaterMelon / Pumpkin Server**: Licensed under the [GNU General Public License v3.0 (GPLv3)](LICENSE).
* **Plugin API (`pumpkin-plugin-api` & `pumpkin-plugin-wit`)**: Dual-licensed under [MIT](crates/pumpkin-plugin-api/LICENSE-MIT) OR [Apache-2.0](crates/pumpkin-plugin-api/LICENSE-APACHE).
* **Third-Party Assets & Data**: See [assets/NOTICE.md](assets/NOTICE.md) for full details.
