#!/bin/sh
# Prépare le kit du nœud à publier sur le site (https://mycels.xyz/node/…) :
# binaires statiques de mycel-node (x86_64, aarch64), fichiers du kit, SHA256SUMS.
#
#   sh deploy/node/package.sh apps/landing/dist/node
#
# Les binaires sont construits dans Docker (rust:alpine, musl), depuis la racine du dépôt.
# aarch64 passe par l'émulation (lent) : MYCEL_NODE_ARCHES="x86_64 aarch64" pour l'inclure.
set -eu
ARCHES="${MYCEL_NODE_ARCHES:-x86_64}"
OUT="${1:?dossier de sortie}"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
mkdir -p "$OUT/tor" "$OUT/node"

for ARCH in $ARCHES; do
  case "$ARCH" in
    x86_64) PLATFORM=linux/amd64 ;;
    aarch64) PLATFORM=linux/arm64 ;;
  esac
  docker run --rm --platform "$PLATFORM" -v "$ROOT:/src" -w /src \
    -e CARGO_TARGET_DIR=/src/target/node-$ARCH rust:1-alpine \
    sh -c 'apk add --no-cache musl-dev gcc g++ make cmake perl >/dev/null && cargo build --release --locked -p mycel-node'
  cp "$ROOT/target/node-$ARCH/release/mycel-node" "$OUT/mycel-node-$ARCH"
done

cp "$ROOT/deploy/node/install.sh" "$ROOT/deploy/node/compose.yaml" "$ROOT/deploy/node/Caddyfile" "$OUT/"
cp "$ROOT/deploy/node/tor/Dockerfile" "$ROOT/deploy/node/tor/torrc" "$OUT/tor/"
cp "$ROOT/deploy/node/node/Dockerfile" "$OUT/node/"
# Fins de ligne Unix, même si le dépôt a été extrait sous Windows.
find "$OUT" -type f ! -name 'mycel-node-*' -exec sed -i 's/\r$//' {} +
(cd "$OUT" && sha256sum mycel-node-* > SHA256SUMS)
echo "Kit du nœud prêt dans $OUT"
