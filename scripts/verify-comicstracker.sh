#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SOURCE_DIR="$ROOT_DIR/sources/fr.comicstracker"
SOURCE_ID="fr.comicstracker"
BASE_URL="${COMICSTRACKER_BASE_URL:-https://comics-tracker.net}"
USER_AGENT="${COMICSTRACKER_USER_AGENT:-Mozilla/5.0 (Aidoku)}"

fetch() {
	local url="$1"
	curl -fsSL \
		--retry 2 \
		--retry-delay 1 \
		--connect-timeout 10 \
		--max-time 30 \
		-A "$USER_AGENT" \
		"${@:2}" \
		"$url"
}

require_contains() {
	local label="$1"
	local body="$2"
	local needle="$3"

	if ! grep -Fq "$needle" <<<"$body"; then
		echo "missing $label: $needle" >&2
		exit 1
	fi

	echo "ok $label"
}

require_regex() {
	local label="$1"
	local body="$2"
	local pattern="$3"

	if ! grep -Eq "$pattern" <<<"$body"; then
		echo "missing $label: $pattern" >&2
		exit 1
	fi

	echo "ok $label"
}

echo "Checking live Comics Tracker data..."
letter_html="$(fetch "$BASE_URL/series/b")"
recent_html="$(fetch "$BASE_URL/recent")"
serie_html="$(fetch "$BASE_URL/serie/bone_1991")"
album_html="$(fetch "$BASE_URL/comics/bone_1995_t1")"
search_json="$(fetch "$BASE_URL/api/search?q=bone&scope=all&langue=vf&page=0&limit=60")"

require_contains "letter series" "$letter_html" '"first_issue_id":"'
require_contains "recent albums" "$recent_html" '"editions":[{"id":"'
require_contains "series info" "$serie_html" '"serieInfo":{"title":"Bone"'
require_contains "series albums" "$serie_html" '"id":"bone_1995_t1"'
require_contains "search series" "$search_json" '"id":"bone_1991"'
require_contains "search albums" "$search_json" '"id":"bone_1995_t1"'

link="$(grep -Eo '"link":"[^"]+"' <<<"$album_html" | head -n 1 | cut -d'"' -f4 || true)"
prefix="$(printf %s "$link" | base64 | tr -d '\n=' | tr '+/' '-_')"
pages="$(fetch "$BASE_URL/api/r2-proxy/list?prefix64=$prefix" -i)"
require_regex "page list" "$pages" '"comics/[^"]+\.(jpg|jpeg|png|webp)"'
require_regex "image signature" "$pages" '^x-pages-query: .+'

if ! command -v aidoku >/dev/null 2>&1; then
	echo "aidoku CLI is required for packaging and public build" >&2
	exit 1
fi

echo "Checking Rust source..."
(
	cd "$SOURCE_DIR"
	cargo fmt --check
	cargo check --target wasm32-unknown-unknown
)

echo "Packaging and verifying all local sources..."
build_files=()
while IFS= read -r manifest; do
	source_dir="${manifest%/Cargo.toml}"
	echo "Packaging $(basename "$source_dir")..."
	(
		cd "$source_dir"
		aidoku package
		aidoku verify package.aix
	)
	build_files+=("$source_dir/package.aix")
done < <(find "$ROOT_DIR/sources" -mindepth 2 -maxdepth 2 -name Cargo.toml -print | sort)

echo "Rebuilding public source list..."
TMP_PUBLIC="$(mktemp -d)"
trap 'rm -rf "$TMP_PUBLIC"' EXIT
aidoku build "${build_files[@]}" -o "$TMP_PUBLIC"

mkdir -p "$ROOT_DIR/public/icons" "$ROOT_DIR/public/sources"
cp "$TMP_PUBLIC/index.json" "$ROOT_DIR/public/index.json"
cp "$TMP_PUBLIC/index.min.json" "$ROOT_DIR/public/index.min.json"

for generated in "$TMP_PUBLIC/icons"/*.png; do
	[ -e "$generated" ] || continue
	base_name="$(basename "$generated")"
	target="$ROOT_DIR/public/icons/$base_name"
	if [[ "$base_name" == "$SOURCE_ID"-v*.png || ! -e "$target" ]]; then
		cp "$generated" "$target"
	fi
done

for generated in "$TMP_PUBLIC/sources"/*.aix; do
	[ -e "$generated" ] || continue
	base_name="$(basename "$generated")"
	target="$ROOT_DIR/public/sources/$base_name"
	if [[ "$base_name" == "$SOURCE_ID"-v*.aix || ! -e "$target" ]]; then
		cp "$generated" "$target"
	fi
done

echo "Comics Tracker verification complete."
