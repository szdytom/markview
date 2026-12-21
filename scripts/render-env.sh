#!/usr/bin/env bash
set -euo pipefail

case "$#:${1:-}" in
  0:|1:--update) ;;
  *) echo "Usage: $0 [--update]" >&2; exit 2 ;;
esac

root=$(cd "$(dirname "$0")/.." && pwd)
image=$(cat "$root/ci/render/image")
engine=${MARKVIEW_CONTAINER_ENGINE:-}
if [[ -z "$engine" ]]; then
  if command -v podman >/dev/null; then engine=podman; else engine=docker; fi
fi
digest="${image##*@sha256:}"
cache="${XDG_CACHE_HOME:-$HOME/.cache}/markview/render/$digest"
mkdir -p "$cache/cargo"
# Linked worktrees all appear at `/workspace` inside the container. Cargo can
# consider a sibling's newer artifacts fresh for an older source file.
if [[ -f "$root/.git" ]]; then
  # Let Cargo create and tag the directory for use with `cargo clean`.
  target=(--env "CARGO_TARGET_DIR=/workspace/target/render/$digest")
else
  mkdir -p "$cache/target"
  target=(--volume "$cache/target:/target")
fi
userns=()
if [[ "${engine##*/}" == podman ]]; then userns=(--userns=keep-id); fi
printf 'Rendering environment: %s\n' "$image"
exec "$engine" run --rm --platform linux/amd64 --network=host "${userns[@]}" \
  --user "$(id -u):$(id -g)" \
  --volume "$root:/workspace" \
  --volume "$cache/cargo:/cargo" \
  "${target[@]}" \
  --env HTTP_PROXY --env HTTPS_PROXY --env ALL_PROXY --env NO_PROXY \
  --env http_proxy --env https_proxy --env all_proxy --env no_proxy \
  --workdir /workspace "$image" "$@"
