#!/bin/bash
# Installs the root-owned Brave Origin engine updater and its systemd timer.
# Run as root: sudo ./tools/install-engine-updater.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)

install -Dm0755 "$here/vector-origin-engine-update" /usr/local/bin/vector-origin-engine-update
install -Dm0644 "$here/vector-origin-engine-update.service" /etc/systemd/system/vector-origin-engine-update.service
install -Dm0644 "$here/vector-origin-engine-update.timer" /etc/systemd/system/vector-origin-engine-update.timer

systemctl daemon-reload
systemctl enable --now vector-origin-engine-update.timer
echo "Vector Origin engine updater installed and enabled"
