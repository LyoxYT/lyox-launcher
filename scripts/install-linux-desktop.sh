#!/usr/bin/env bash
set -euo pipefail

app_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
if [[ -x "$app_dir/lyox-launcher" ]]; then
    launcher="$app_dir/lyox-launcher"
elif [[ -x "$app_dir/target/release/lyox-launcher" ]]; then
    launcher="$app_dir/target/release/lyox-launcher"
else
    printf 'Could not find lyox-launcher. Build the release executable first.\n' >&2
    exit 1
fi

if [[ -f "$app_dir/lyox-launcher.svg" ]]; then
    icon_source="$app_dir/lyox-launcher.svg"
else
    icon_source="$app_dir/Files/Images/Lx.svg"
fi
if [[ ! -f "$icon_source" ]]; then
    printf 'Could not find the Lyox SVG icon.\n' >&2
    exit 1
fi

data_home="${XDG_DATA_HOME:-$HOME/.local/share}"
applications_dir="$data_home/applications"
icons_dir="$data_home/icons/hicolor/scalable/apps"
icon_path="$icons_dir/lyox-launcher.svg"
desktop_path="$applications_dir/net.lyox.Launcher.desktop"

install -Dm644 "$icon_source" "$icon_path"
install -d "$applications_dir"

escaped_launcher="${launcher//\\/\\\\}"
escaped_launcher="${escaped_launcher//\"/\\\"}"
cat > "$desktop_path" <<EOF
[Desktop Entry]
Version=1.0
Type=Application
Name=Lyox Launcher
Comment=Launcher for compatible VIctory-based game forks
Exec="$escaped_launcher"
Icon=$icon_path
Terminal=false
Categories=Game;Utility;
StartupWMClass=lyox-launcher
EOF

printf 'Installed Lyox Launcher desktop entry: %s\n' "$desktop_path"
