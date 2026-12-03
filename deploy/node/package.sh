#!/bin/sh
# Prépare les fichiers du nœud publiés sur le site (https://mycels.xyz/node/…) :
#   mycel-node-linux-x86_64        binaire statique (musl), construit dans Docker
#   mycel-node-windows-x86_64.exe  construit avec cargo (sous Windows)
#   install.sh, SHA256SUMS
# Les autres systèmes (macOS, Linux ARM) viennent de la CI (.github/workflows/node.yml) : déposer
# leurs binaires dans le dossier de sortie avant de relancer ce script pour le SHA256SUMS.
#
#   sh deploy/node/package.sh apps/landing/dist/node
set -eu
OUT="${1:?dossier de sortie}"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
mkdir -p "$OUT"

if [ "${MYCEL_NODE_SKIP_BUILD:-}" != 1 ]; then
  # Chemin du dépôt pour Docker (sous Git Bash : C:/…).
  MOUNT="$( (cd "$ROOT" && pwd -W) 2>/dev/null || echo "$ROOT")"
  MSYS_NO_PATHCONV=1 docker run --rm -v "$MOUNT:/src" -w /src \
    -e CARGO_TARGET_DIR=/src/target/node-x86_64 rust:1-alpine \
    sh -c 'apk add --no-cache musl-dev gcc g++ make cmake perl >/dev/null && cargo build --release --locked -p mycel-node'
  case "$(uname -s)" in
    MINGW* | MSYS* | CYGWIN*) (cd "$ROOT" && cargo build --release --locked -p mycel-node) ;;
  esac
fi
cp "$ROOT/target/node-x86_64/release/mycel-node" "$OUT/mycel-node-linux-x86_64"
[ -f "$ROOT/target/release/mycel-node.exe" ] && cp "$ROOT/target/release/mycel-node.exe" "$OUT/mycel-node-windows-x86_64.exe"
cp "$ROOT/deploy/node/install.sh" "$OUT/"
# Fins de ligne Unix, même si le dépôt a été extrait sous Windows.
sed -i 's/\r$//' "$OUT/install.sh"
(cd "$OUT" && sha256sum mycel-node-* | sed 's/ \*/  /' > SHA256SUMS)
echo "Fichiers du nœud prêts dans $OUT :"
cat "$OUT/SHA256SUMS"
