#!/bin/sh
# Nœud Mycel : installation en une commande, sur un serveur Linux avec Docker.
#
#   curl -fsSL https://mycels.xyz/node/install.sh | sh -s -- 0xVOTRE_PORTEFEUILLE [domaine]
#
# Ce que ça fait :
#   1. télécharge le kit du nœud dans ~/mycel-node (ou $MYCEL_NODE_DIR) et vérifie le binaire ;
#   2. démarre trois conteneurs : un pont Tor privé, le relais WebSocket, Caddy (HTTPS) ;
#   3. affiche le lien d'enregistrement : vous le signez avec votre portefeuille sur le site.
#
# Il faut : Docker (avec « docker compose »), les ports 80 et 443 ouverts, une IP publique.
# Le portefeuille sert seulement à relier le nœud à vous. Aucune clé privée n'est demandée.
set -eu

SITE="${MYCEL_SITE:-https://mycels.xyz}"
API="${MYCEL_API:-https://api.mycels.xyz}"
DIR="${MYCEL_NODE_DIR:-$HOME/mycel-node}"

say() { printf '%s\n' "$*"; }
die() { printf 'Erreur : %s\n' "$*" >&2; exit 1; }

WALLET="$(printf '%s' "${1:-}" | tr 'A-F' 'a-f')"
DOMAIN="${2:-}"
case "$WALLET" in
  0x????????????????????????????????????????) ;;
  *) die "adresse de portefeuille attendue (0x suivi de 40 caractères). Exemple :
  curl -fsSL $SITE/node/install.sh | sh -s -- 0xVOTRE_PORTEFEUILLE" ;;
esac
printf '%s' "${WALLET#0x}" | grep -Eq '^[0-9a-f]{40}$' || die "adresse de portefeuille invalide"

command -v docker >/dev/null 2>&1 || die "Docker n'est pas installé : https://docs.docker.com/engine/install/"
docker compose version >/dev/null 2>&1 || die "« docker compose » est absent : installez le plugin Compose de Docker"
command -v curl >/dev/null 2>&1 || die "curl est absent"

case "$(uname -m)" in
  x86_64 | amd64) ARCH=x86_64 ;;
  aarch64 | arm64) ARCH=aarch64 ;;
  *) die "processeur non pris en charge : $(uname -m)" ;;
esac

# Nom de domaine : le vôtre, sinon <ip>.sslip.io (résout vers votre IP, certificat HTTPS gratuit).
if [ -z "$DOMAIN" ]; then
  IP="$(curl -fsS4 --max-time 10 "$API/mycel/nodes/whoami")" || die "adresse IP publique introuvable"
  printf '%s' "$IP" | grep -Eq '^[0-9]{1,3}(\.[0-9]{1,3}){3}$' || die "adresse IP publique inattendue : $IP"
  DOMAIN="$(printf '%s' "$IP" | tr . -).sslip.io"
fi
say "Nœud Mycel"
say "  portefeuille : $WALLET"
say "  adresse      : wss://$DOMAIN/tor"
say "  dossier      : $DIR"

mkdir -p "$DIR/tor" "$DIR/node"
cd "$DIR"
fetch() { curl -fsSL --max-time 120 "$SITE/node/$1" -o "$2" || die "téléchargement de $1 impossible"; }
fetch compose.yaml compose.yaml
fetch Caddyfile Caddyfile
fetch tor/Dockerfile tor/Dockerfile
fetch tor/torrc tor/torrc
fetch node/Dockerfile node/Dockerfile
fetch SHA256SUMS SHA256SUMS
grep -Eq " [*]?mycel-node-$ARCH\$" SHA256SUMS || die "pas encore de nœud pour ce processeur ($ARCH) : x86_64 seulement pour l'instant"
fetch "mycel-node-$ARCH" node/mycel-node
EXPECTED="$(grep -E " [*]?mycel-node-$ARCH\$" SHA256SUMS | cut -d' ' -f1)"
ACTUAL="$(sha256sum node/mycel-node | cut -d' ' -f1)"
[ -n "$EXPECTED" ] && [ "$EXPECTED" = "$ACTUAL" ] || die "le binaire téléchargé ne correspond pas à SHA256SUMS"
chmod 755 node/mycel-node

umask 077
cat > .env <<EOF
MYCEL_NODE_WALLET=$WALLET
MYCEL_NODE_DOMAIN=$DOMAIN
EOF
umask 022

# Raccourci pour l'opérateur : « ~/mycel-node/mycel-node status ».
cat > mycel-node <<EOF
#!/bin/sh
cd "$DIR" && exec docker compose exec -T node mycel-node "\$@"
EOF
chmod 755 mycel-node

say "Démarrage (première fois : une minute environ)…"
docker compose up -d --build

# Le pont Tor écrit son empreinte au premier démarrage.
LINK=""
i=0
while [ $i -lt 60 ]; do
  LINK="$(docker compose exec -T node mycel-node link 2>/dev/null)" && break
  i=$((i + 1))
  sleep 3
done
[ -n "$LINK" ] || die "le pont Tor ne démarre pas : « cd $DIR && docker compose logs tor »"

say ""
say "Le nœud tourne. Dernière étape : ouvrez ce lien et signez avec votre portefeuille."
say "Mycel vérifie alors que le nœud répond, puis le donne aux utilisateurs."
say ""
say "  $LINK"
say ""
say "Suivi : $DIR/mycel-node status   ou   $SITE/nodes?wallet=$WALLET"
say "Arrêt : cd $DIR && docker compose down"
