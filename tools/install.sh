#!/bin/sh
# Adds the Vector Origin pacman repository and installs Vector Origin.
# One-liner:
#   curl -fsSL --retry 3 https://raw.githubusercontent.com/coffeecode3d/vector-origin/main/tools/install.sh | sudo sh
set -eu

if [ "$(id -u)" -ne 0 ]; then
  echo "Run as root, for example: curl -fsSL .../tools/install.sh | sudo sh" >&2
  exit 1
fi

case "$(uname -m)" in
  aarch64|arm64) arch=aarch64 ;;
  x86_64|amd64) arch=x86_64 ;;
  *) echo "vector-origin: unsupported architecture $(uname -m)" >&2; exit 1 ;;
esac

repo=${VECTOR_ORIGIN_REPO:-coffeecode3d/vector-origin}
server="https://github.com/$repo/releases/download/repo-$arch"
conf=/etc/pacman.d/vector-origin.conf

cat > "$conf" <<EOF
[vector-origin]
SigLevel = Optional TrustAll
Server = $server
EOF

if ! grep -Fqx 'Include = /etc/pacman.d/vector-origin.conf' /etc/pacman.conf; then
  printf '\nInclude = /etc/pacman.d/vector-origin.conf\n' >> /etc/pacman.conf
fi

pacman -Sy --noconfirm
pacman -S --noconfirm --needed vector-origin
echo
echo "Vector Origin is installed. Start it as 'vector-origin' or from the app launcher."
echo "Update it together with the rest of the system using 'sudo pacman -Syu'."
