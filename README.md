# Lyox Launcher

A desktop launcher for compatible VIctory-based forks, including Larp and LarpCity, using user-supplied game files. Windows 10/11 and Linux x86_64 are supported.

## Build

```sh
cargo build --release
```

On Windows, the executable is `target/release/lyox-launcher.exe`. On Linux, it is `target/release/lyox-launcher`. Linux launches a compatible VIctory fork through its `linux/run.sh` wrapper and requires a configured Steam Proton or umu-launcher installation. The Linux package does not include the game, fork runtime, or Proton. Run `scripts/install-linux-desktop.sh` from the project directory (or `install-linux-desktop.sh` from the release package) to register the app name and icon with your desktop dock.

Choose the fork package folder and the game folder containing `game_scarlett_master.exe`. Folder selections are saved automatically in the platform's LyoxLauncher configuration directory.

## Features

Current development version: **v0.2.1**.

- Launch with Series S or Series X profile on Windows or Linux.
- Optional intro movie skip through `LARP_SKIP_INTRO`.
- Optional Discord Rich Presence. Create a Discord application, enter its Application ID in Lyox's Discord tab, customize Details and State, then enable it. Discord desktop must be running; Lyox clears its activity when the game stops or the launcher closes.
- Servers page (Windows): browse the public servers of [AmericasM](https://americasm.tech), a separate multiplayer program, and join one with your installed copy. Lyox does not include or download AmericasM.
- Startup graphics: resolution, frame-rate cap, upscaler, upscaler mode, texture detail, and streaming budget.
- Optional save data root, nested ASAV slot discovery, metadata display, and backup copies. Story payload edits are not supported because the payload is encrypted and integrity checked.
- Linux default Larp data location follows XDG: `$XDG_DATA_HOME/larp/data` or `~/.local/share/larp/data`.

Lyox does not contain, download, or modify game files or fork runtimes.
