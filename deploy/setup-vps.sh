#!/usr/bin/env bash
# Prépare un VPS Ubuntu (24.04 ou 26.04) pour la passerelle Mycel.
# Conçu pour un serveur qui fait déjà tourner d'autres services :
# - pas de mise à jour complète du système (elle pourrait redémarrer des services) ;
# - n'installe que Docker ;
# - ne modifie pas les règles existantes du pare-feu, et n'ouvre 80/443 qu'avec --public.
#
#   sudo bash setup-vps.sh PORT_SSH            # mode tunnel (sans domaine)
#   sudo bash setup-vps.sh PORT_SSH --public   # production : ouvre aussi 80 et 443
set -euo pipefail

if [ "$(id -u)" -ne 0 ]; then
  echo "Lance ce script en root : sudo bash setup-vps.sh PORT_SSH" >&2
  exit 1
fi

SSH_PORT="${1:-}"
case "$SSH_PORT" in
  ''|*[!0-9]*) echo "Donne le port SSH en premier argument, par exemple : sudo bash setup-vps.sh 22" >&2; exit 1 ;;
esac
PUBLIC="${2:-}"

if ! command -v docker >/dev/null 2>&1; then
  echo "==> Installation de Docker (dépôt officiel)"
  apt-get update
  DEBIAN_FRONTEND=noninteractive apt-get -y install ca-certificates curl
  install -m 0755 -d /etc/apt/keyrings
  curl -fsSL https://download.docker.com/linux/ubuntu/gpg -o /etc/apt/keyrings/docker.asc
  chmod a+r /etc/apt/keyrings/docker.asc
  . /etc/os-release
  echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/docker.asc] https://download.docker.com/linux/ubuntu ${VERSION_CODENAME} stable" \
    > /etc/apt/sources.list.d/docker.list
  apt-get update
  DEBIAN_FRONTEND=noninteractive apt-get -y install docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin
  systemctl enable --now docker
else
  echo "==> Docker déjà installé : $(docker --version)"
fi

echo "==> Dossier /opt/mycel (root seulement)"
install -d -m 0700 /opt/mycel

if command -v ufw >/dev/null 2>&1; then
  echo "==> Pare-feu : le port SSH $SSH_PORT reste autorisé"
  ufw allow "$SSH_PORT/tcp" >/dev/null
  if [ "$PUBLIC" = "--public" ]; then
    echo "==> Pare-feu : ouverture de 80 et 443 (production)"
    ufw allow 80/tcp >/dev/null
    ufw allow 443/tcp >/dev/null
    ufw allow 443/udp >/dev/null
  fi
  ufw status | sed 's/^/    /'
fi

echo
echo "Terminé."
