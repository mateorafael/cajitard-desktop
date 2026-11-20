#!/usr/bin/env bash
# Publish a tagged desktop release on the free Cloudflare relay (static assets, next to the APK):
#   GitHub release assets -> public/app/desktop/ -> desktop.json -> wrangler deploy -> live sha check.
# Usage: scripts/publish-desktop.sh v0.1.0 "nota 1" "nota 2"     (latest.json for Android is never touched)
set -euo pipefail
TAG=${1:?tag, e.g. v0.1.0}; shift || true
V=${TAG#v}
REPO=mateorafael/cajitard-desktop
WORKER=${WORKER:-/workspace/cajitard-relay/worker}
BASE=https://cajitard-relay.cajitard.workers.dev
OUT="$WORKER/public/app/desktop"
GUIDE=${GUIDE:-/workspace/listo-pos/app/app/src/main/assets/guia-listo-pos.pdf}   # same illustrated guide as the APK (read-only source)
TMP=$(mktemp -d); trap 'rm -rf "$TMP"' EXIT
gh release download "$TAG" -R "$REPO" -D "$TMP" -p '*setup.exe' -p '*.dmg' -p '*portable.zip'
WIN=$(ls "$TMP"/*setup.exe | head -1); MAC=$(ls "$TMP"/*.dmg 2>/dev/null | head -1 || true)
mkdir -p "$OUT"
for f in "$TMP"/*; do
  [ "$(stat -c%s "$f")" -lt 26214400 ] || { echo "$(basename "$f") > 25 MiB (límite gratis de Cloudflare)"; exit 1; }
  cp "$f" "$OUT/"
done
NOTES=$(printf '%s\n' "$@" | python3 -c 'import sys,json; print(json.dumps(" · ".join(l.strip() for l in sys.stdin if l.strip())))')
entry() { local f=$1; [ -n "$f" ] || { echo null; return; }
  printf '{"versionName":"%s","url":"%s/app/desktop/%s","sha256":"%s","size":%s,"notes":%s}' \
    "$V" "$BASE" "$(basename "$f")" "$(sha256sum "$f" | cut -d' ' -f1)" "$(stat -c%s "$f")" "$NOTES"; }
python3 - "$WORKER/public/app/desktop.json" "$(entry "$WIN")" "$(entry "$MAC")" <<'PY'
import json, sys
path, w, m = sys.argv[1], json.loads(sys.argv[2]), json.loads(sys.argv[3])
old = {}
try: old = json.load(open(path))
except Exception: pass
d = {"windows": w or old.get("windows"), "mac": m or old.get("mac")}
json.dump(d, open(path, "w"), ensure_ascii=False, indent=2); open(path, "a").write("\n")
print(json.dumps(d, ensure_ascii=False, indent=2))
PY
# keep only the files the manifest points to
python3 - "$WORKER/public/app/desktop.json" "$OUT" <<'PY'
import json, os, sys
d = json.load(open(sys.argv[1])); keep = {os.path.basename(e["url"]) for e in d.values() if e}
keep |= {n.replace("-setup.exe", "-portable.zip") for n in keep if n.endswith("-setup.exe")}
for n in os.listdir(sys.argv[2]):
    if n not in keep: os.remove(os.path.join(sys.argv[2], n))
PY
# "Ayuda con configuración" opens $BASE/app/guia-cajitard.pdf: publish the APK's guide next to the installers
cp "$GUIDE" "$WORKER/public/app/guia-cajitard.pdf"
[ -x "$WORKER/node_modules/.bin/wrangler" ] || (cd "$WORKER" && npm ci --no-audit --no-fund >/dev/null)
(cd "$WORKER" && npx wrangler deploy >/dev/null)
sleep 3
LIVE=$(curl -fsS "$BASE/app/desktop.json?t=$(date +%s)")
for f in "$WIN" $MAC; do
  S=$(sha256sum "$f" | cut -d' ' -f1); echo "$LIVE" | grep -q "$S" || { echo "manifiesto en vivo no coincide"; exit 1; }
  GOT=$(curl -fsS "$BASE/app/desktop/$(basename "$f")" | sha256sum | cut -d' ' -f1); [ "$GOT" = "$S" ] || { echo "sha en vivo no coincide: $(basename "$f")"; exit 1; }
  echo "OK $BASE/app/desktop/$(basename "$f") $S"
done
G=$(sha256sum "$GUIDE" | cut -d' ' -f1); [ "$(curl -fsS "$BASE/app/guia-cajitard.pdf" | sha256sum | cut -d' ' -f1)" = "$G" ] || { echo "guía en vivo no coincide"; exit 1; }
echo "OK $BASE/app/guia-cajitard.pdf $G"
curl -fsS "$BASE/app/latest.json" | grep -q '"versionName"' && echo "latest.json (Android) intacto"
