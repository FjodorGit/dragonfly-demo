#!/usr/bin/env bash
# Deploys the working tree: the server's own ~/.dotfiles config plus dragonfly (deploy/flake.nix).
# Secrets come from deploy/secrets/{env,caddy.env} and are installed to /etc/dragonfly when present.
set -euo pipefail

server=${DRAGONFLY_SERVER:-fjk@178.63.251.83}
root=$(cd "$(dirname "$0")/.." && pwd)

rsync -az --delete \
  --exclude /target --exclude /data --exclude /reports --exclude /.git \
  --exclude /.envrc --exclude /.direnv --exclude /deploy/secrets \
  --exclude /web/node_modules --exclude /web/dist --exclude result \
  "$root/" "$server:Projects/dragonfly/"
ssh "$server" mkdir -p Projects/dragonfly-deploy
rsync -az "$root/deploy/flake.nix" "$server:Projects/dragonfly-deploy/flake.nix"
if [ -d "$root/deploy/secrets" ]; then
  rsync -az --chmod=F600,D700 "$root/deploy/secrets/env" "$root/deploy/secrets/caddy.env" \
    "$server:.dragonfly-secrets/"
fi

ssh -t "$server" '
  set -e
  cd ~/Projects/dragonfly-deploy
  nix flake update
  secrets=
  if [ -d ~/.dragonfly-secrets ]; then
    sudo install -d -m 755 /etc/dragonfly
    for f in ~/.dragonfly-secrets/*; do sudo install -m 600 "$f" /etc/dragonfly/; done
    rm -r ~/.dragonfly-secrets
    secrets=1
  fi
  sudo nixos-rebuild switch --flake .#server
  # Secrets live outside Nix, so a switch alone does not pick up their changes.
  if [ -n "$secrets" ]; then
    sudo systemctl reload caddy
    sudo systemctl try-restart dragonfly-serve
  fi
'
