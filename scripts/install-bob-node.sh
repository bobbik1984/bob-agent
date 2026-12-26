#!/usr/bin/env bash
# 90-second Linux one-liner installer for Bob Cloud Hub (Docker-first with native fallback).
# After startup, open the printed URL in any phone or desktop browser—no manual Nginx/SSH setup required.
set -euo pipefail

PORT="${BOB_PORT:-8787}"
INSTALL_DIR="${BOB_INSTALL_DIR:-$HOME/bob-hub}"
LABEL="${BOB_NODE_LABEL:-$(hostname -s 2>/dev/null || echo 'Bob Hub')}"

echo "=== Bob Cloud Hub Installer ==="
echo "Install directory : $INSTALL_DIR"
echo "HTTP port         : $PORT"

# Detect local AI coding CLIs (informational only; never reads credentials)
DETECTED_TOOLS=()
for tool in codex claude agy dsh pi; do
  if command -v "$tool" >/dev/null 2>&1; then
    DETECTED_TOOLS+=("$tool")
  fi
done
if [ "${#DETECTED_TOOLS[@]}" -gt 0 ]; then
  echo "Detected local CLIs: ${DETECTED_TOOLS[*]}"
else
  echo "Detected local CLIs: none (BYOK direct model keys & HTML Review Guard work out of the box)"
fi

mkdir -p "$INSTALL_DIR/data"
chmod 700 "$INSTALL_DIR/data"

if command -v docker >/dev/null 2>&1 && docker compose version >/dev/null 2>&1; then
  cat > "$INSTALL_DIR/docker-compose.yml" <<EOF
services:
  bob-node:
    image: ${BOB_IMAGE:-ghcr.io/bobbik1984/bob-node:latest}
    container_name: bob-hub
    restart: unless-stopped
    shm_size: "1gb"
    environment:
      - BOB_NODE_BIND=0.0.0.0:8787
      - BOB_NODE_DATA_DIR=/var/lib/bob-node
      - BOB_NODE_STATIC_DIR=/usr/share/bob-app/dist
      - BOB_NODE_LABEL=${LABEL}
    volumes:
      - ./data:/var/lib/bob-node
    ports:
      - "${PORT}:8787"
EOF
  (cd "$INSTALL_DIR" && docker compose pull && docker compose up -d)
else
  echo "Docker Compose not found. Please install Docker or build from source with:"
  echo "  cargo build --release -p bob-node"
  echo "  ./target/release/bob-node --bind 0.0.0.0:${PORT} --data-dir ${INSTALL_DIR}/data --static-dir apps/bob-app/dist"
  exit 1
fi

HOST_IP="$(hostname -I 2>/dev/null | awk '{print $1}' || echo '127.0.0.1')"
echo ""
echo "Bob Cloud Hub is running!"
echo "Open in any phone or desktop browser (no app install required):"
echo "  http://${HOST_IP}:${PORT}/"
echo ""
echo "Optional custom domain + HTTPS later:"
echo "  Use deploy/docker-compose.yml with --profile domain and BOB_PUBLIC_DOMAIN=bob.yourdomain.com"
