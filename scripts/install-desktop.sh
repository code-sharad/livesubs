#!/usr/bin/env bash
# Add this checkout to the current user's application menu.
set -euo pipefail
cd "$(dirname "$0")/.."
./run.sh --version
apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
mkdir -p "$apps"
# Desktop Entry uses an additional quoting layer for Exec, including literal %.
root=${PWD//\\/\\\\}
exec_path=${root//\\/\\\\}
exec_path=${exec_path//\"/\\\\\"}
exec_path=${exec_path//\$/\\\\$}
exec_path=${exec_path//\`/\\\\\`}
exec_path=${exec_path//%/%%}
cat > "$apps/livesubs.desktop" <<EOF_DESKTOP
[Desktop Entry]
Type=Application
Name=LiveSubs
Comment=Show live subtitles for system audio
Exec="$exec_path/run.sh"
Icon=$root/scripts/livesubs.svg
Terminal=false
Categories=Utility;Accessibility;
StartupWMClass=livesubs
EOF_DESKTOP
echo "Added LiveSubs to the application menu. Keep this project folder in place."
