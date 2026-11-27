#!/usr/bin/env bash
# Prépare un VPS Ubuntu 24.04 neuf pour la passerelle Mycel.
# À lancer une seule fois, en root :  sudo bash setup-vps.sh
set -euo pipefail

if [ "$(id -u)" -ne 0 ]; then
  echo "Lance ce script en root : sudo bash setup-vps.sh" >&2
  exit 1
fi

echo "==> Mises à jour du système"
apt-get update
DEBIAN_FRONTEND=noninteractive apt-get -y upgrade
DEBIAN_FRONTEND=noninteractive apt-get -y install ca-certificates curl git ufw unattended-upgrades

echo "==> Mises à jour de sécurité automatiques"
dpkg-reconfigure -f noninteractive unattended-upgrades

echo "==> Docker (dépôt officiel)"
install -m 0755 -d /etc/apt/keyrings
curl -fsSL https://download.docker.com/linux/ubuntu/gpg -o /etc/apt/keyrings/docker.asc
chmod a+r /etc/apt/keyrings/docker.asc
. /etc/os-release
echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/docker.asc] https://download.docker.com/linux/ubuntu ${VERSION_CODENAME} stable" \
  > /etc/apt/sources.list.d/docker.list
apt-get update
DEBIAN_FRONTEND=noninteractive apt-get -y install docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin
systemctl enable --now docker

echo "==> Utilisateur dédié 'mycel'"
if ! id mycel >/dev/null 2>&1; then
  adduser --disabled-password --gecos "" mycel
fi
# Attention : le groupe docker donne des droits équivalents à root.
usermod -aG docker mycel

echo "==> Pare-feu : SSH, HTTP et HTTPS seulement"
ufw default deny incoming
ufw default allow outgoing
ufw allow OpenSSH
ufw allow 80/tcp
ufw allow 443/tcp
ufw allow 443/udp
ufw --force enable

echo
echo "Terminé. Suite : voir deploy/README.md (clé de déploiement GitHub, .env, lancement)."
