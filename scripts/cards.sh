#!/usr/bin/env bash
# Regenerates the README cards and the social preview with cardshot
# (https://github.com/whosdrix/cardshot). Start it first:
#
#   docker run -p 3000:3000 ghcr.io/whosdrix/cardshot
#   scripts/cards.sh
#
# Set CARDSHOT_URL if it listens somewhere else.
set -euo pipefail

CARDSHOT="${CARDSHOT_URL:-http://localhost:3000}"
OUT="$(cd "$(dirname "$0")/.." && pwd)/.github/assets"
mkdir -p "$OUT"

card() {
  local file="$1"
  shift
  local args=()
  for pair in "$@"; do args+=(--data-urlencode "$pair"); done
  curl -fsS -G "$CARDSHOT/og" "${args[@]}" -o "$OUT/$file"
  echo "$file"
}

# The mark: the main line and a spur leaving it.
LOGO_SVG='<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 44 44"><rect width="44" height="44" rx="10" fill="#2dd4bf"/><g fill="none" stroke="#09090b" stroke-width="4.5" stroke-linecap="round"><path d="M9 30h26"/><path d="M13 30c10 0 9-15 22-15"/></g></svg>'
LOGO="data:image/svg+xml;base64,$(printf '%s' "$LOGO_SVG" | base64 | tr -d '\n')"
ACCENT=2dd4bf

feature() {
  card "$1.png" template=basic site=spurline "logo=$LOGO" "accent=$ACCENT" "title=$2" "subtitle=$3"
}

feature ports "3000, 3100, 3200." \
  "Worktree N adds N × 100 to every port you list. Main keeps 3000."

feature databases "A real copy of your dev database." \
  "Postgres is cloned with TEMPLATE, or pg_dump if the source is busy. MySQL, SQLite and Redis too."

feature env "Your .env, plus one block." \
  "A managed block in .env.local. spurline down removes it."

feature gc "Gone worktree, gone database." \
  "spurline gc drops what deleted worktrees left behind."

card social-preview.png template=basic w=1280 h=640 \
  title=spurline \
  "subtitle=Give every git worktree its own ports, databases and .env." \
  site=github.com/whosdrix/spurline "logo=$LOGO" "accent=$ACCENT"
