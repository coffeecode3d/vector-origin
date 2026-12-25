#!/bin/sh
# Sync this project to the phone and build the release binary there.
set -eu
HOST=${PHONE_HOST:-192.168.5.180}
REMOTE='/home/coffee/Documents/Default Project/vector-origin'
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
ssh -o BatchMode=yes -o StrictHostKeyChecking=no "root@$HOST" \
  "mkdir -p \"$REMOTE\""
tar -C "$ROOT" --exclude=./target --exclude='*/target' -cf - . | \
  ssh -o BatchMode=yes -o StrictHostKeyChecking=no "root@$HOST" \
  "tar -C \"$REMOTE\" -xf - && chown -R coffee:coffee \"$REMOTE\""
if [ "$#" -gt 0 ]; then
  cmd="$*"
else
  cmd='cargo build --release -p vector-origin'
fi
ssh -o BatchMode=yes -o StrictHostKeyChecking=no "root@$HOST" \
  "sudo -u coffee -H env CARGO_TARGET_DIR=/home/coffee/gpui/target bash -c 'cd \"$REMOTE\" && $cmd'"
