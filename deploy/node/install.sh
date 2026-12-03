#!/bin/sh
# Nœud Mycel : installation en une commande (Linux, macOS).
#
#   curl -fsSL https://mycels.xyz/node/install.sh | sh -s -- 0xVOTRE_PORTEFEUILLE
#   curl -fsSL https://mycels.xyz/node/install.sh | sudo sh -s -- 0xVOTRE_PORTEFEUILLE
#
# Avec sudo (Linux), le nœud démarre avec la machine, avant toute connexion d'un utilisateur.
# Sans sudo, il démarre à l'ouverture de votre session.
#
# Le script télécharge le programme du nœud, vérifie son empreinte (SHA256SUMS), puis lance
# « mycel-node setup » : service du système, port 443 ouvert sur la box (UPnP), certificat
# HTTPS, et lien d'enregistrement à ouvrir dans l'onglet Mining de l'application.
set -eu

SITE="${MYCEL_SITE:-https://mycels.xyz}"

die() { printf 'Erreur : %s\n' "$*" >&2; exit 1; }

WALLET="${1:-}"
printf '%s' "$WALLET" | grep -Eq '^0x[0-9a-fA-F]{40}$' || die "adresse de portefeuille attendue (0x suivi de 40 caractères). Exemple :
  curl -fsSL $SITE/node/install.sh | sh -s -- 0xVOTRE_PORTEFEUILLE"
command -v curl >/dev/null 2>&1 || die "curl est absent"

case "$(uname -s)" in
  Linux) OS=linux ;;
  Darwin) OS=macos ;;
  *) die "système non pris en charge : $(uname -s) (sous Windows, téléchargez le programme depuis l'onglet Mining)" ;;
esac
case "$(uname -m)" in
  x86_64 | amd64) ARCH=x86_64 ;;
  aarch64 | arm64) ARCH=$([ "$OS" = macos ] && echo arm64 || echo aarch64) ;;
  *) die "processeur non pris en charge : $(uname -m)" ;;
esac
FILE="mycel-node-$OS-$ARCH"

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
curl -fsSL --max-time 60 "$SITE/node/SHA256SUMS" -o "$TMP/SHA256SUMS" || die "téléchargement de SHA256SUMS impossible"
EXPECTED="$(grep -E " [*]?$FILE\$" "$TMP/SHA256SUMS" | cut -d' ' -f1)"
[ -n "$EXPECTED" ] || die "pas encore de nœud pour ce système ($OS, $ARCH)"
curl -fsSL --max-time 300 "$SITE/node/$FILE" -o "$TMP/mycel-node" || die "téléchargement du programme impossible"
if command -v sha256sum >/dev/null 2>&1; then
  ACTUAL="$(sha256sum "$TMP/mycel-node" | cut -d' ' -f1)"
else
  ACTUAL="$(shasum -a 256 "$TMP/mycel-node" | cut -d' ' -f1)"
fi
[ "$EXPECTED" = "$ACTUAL" ] || die "le programme téléchargé ne correspond pas à SHA256SUMS"
chmod 755 "$TMP/mycel-node"

# « setup » copie le programme à sa place définitive, installe le service et affiche l'état.
# L'entrée du terminal est rendue à « setup » (le script arrive par un tuyau).
if [ -r /dev/tty ]; then
  "$TMP/mycel-node" setup "$WALLET" < /dev/tty
else
  "$TMP/mycel-node" setup "$WALLET"
fi
