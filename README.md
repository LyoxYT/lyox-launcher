# Lyox Launcher

A Windows desktop launcher for compatible VIctory-based forks, including larp and LarpCity, using user-supplied game files. Requires Windows 10/11 and Rust stable to build. Forks must provide the expected `bin\larp.exe` package layout and compatible `run` command.

## Build

```powershell
cargo build --release
```

The executable is `target\release\lyox-launcher.exe`. Choose a compatible fork package folder (typically contains `configure.cmd` and `bin\larp.exe`) and the game folder (contains `game_scarlett_master.exe`). Folder selections are saved automatically in `%APPDATA%\LyoxLauncher\config.json`.

## Features

Current release: **v0.1.1**.

- Launch with Series S or Series X profile. Lyox suppresses the child console and captures process output into the app's Activity view and `%APPDATA%\LyoxLauncher\launcher.log`.
- Optional intro movie skip through `LARP_SKIP_INTRO`.
- Optional Discord Rich Presence. Create a Discord application, enter its Application ID in Lyox's Discord tab, customize Details and State, then enable it. Discord desktop must be running; Lyox clears its activity when the game stops or the launcher closes.
- Discord's default Details line is `Playing in Lyox Launcher`.
- Credits page links to the Lyox Launcher website at `https://lyox.net/Launcher`.
- Startup graphics: resolution, frame-rate cap, upscaler, upscaler mode, texture detail, and streaming budget.
- Optional save data root. Select the folder containing `7952987A`, that folder itself, or a folder inside it. Lyox passes the normalized data root as `LARP_DATA_DIR`; LarpCity uses `data\7952987A\saves` and `storage` below it. Before launch, the Activity log records LarpCity's effective config paths and checks both folders.
- Nested ASAV slot discovery, metadata display, and backup copies. Story payload edits are not supported because the payload is encrypted and integrity checked.

LarpCity uses `data\7952987A\saves` and `storage` below its configured data root. Other VIctory-derived forks may use different data conventions.

Lyox does not contain, download, or modify game files or fork runtimes.
