#!/usr/bin/env bash
# Runs a command in the Linux build container, on a virtual screen:
#   scripts/linux.sh npm run check
#   scripts/linux.sh npm run dist
#   scripts/linux.sh npm run test:e2e
# Only Docker is needed on the host. Run `npm install` first.
set -euo pipefail
cd "$(dirname "$0")/.."
image=luckyplans-desktop-build
docker build --quiet --file docker/linux.Dockerfile --tag "$image" . >/dev/null
mkdir -p src-tauri/target/cargo-home
exec docker run --rm --init --ipc=host \
  --user "$(id -u):$(id -g)" --env HOME=/tmp \
  --env CARGO_HOME=/app/src-tauri/target/cargo-home \
  --volume "$PWD:/app" --workdir /app "$image" \
  xvfb-run -a -s '-screen 0 1920x1080x24' "$@"
