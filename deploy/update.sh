#!/bin/sh
# Mise à jour Mycel : passerelle (image), configuration, application web, service Tor.
set -eu
cd /tmp/mycel-deploy
# Le Caddyfile est vérifié avant tout : s'il est invalide, rien ne change et le site reste en ligne.
docker run --rm -e MYCEL_DOMAIN="$(grep -E '^MYCEL_DOMAIN=' /opt/mycel/.env | cut -d= -f2-)" \
  -v "$PWD/Caddyfile:/etc/caddy/Caddyfile:ro" caddy:2 caddy validate --config /etc/caddy/Caddyfile
# Image de la passerelle : seulement si une nouvelle a été envoyée.
if [ -f /tmp/mycel-gateway.tar.gz ]; then gunzip -c /tmp/mycel-gateway.tar.gz | docker load; fi
# Image du nœud Mycel du serveur (lancé seulement avec COMPOSE_PROFILES=node dans .env).
if [ -f /tmp/mycel-node.tar.gz ]; then gunzip -c /tmp/mycel-node.tar.gz | docker load; fi
install -m 0644 compose.yaml compose.tunnel.yaml Caddyfile /opt/mycel/
mkdir -p /opt/mycel/tor
install -m 0644 tor/Dockerfile tor/torrc /opt/mycel/tor/
# Application web : remplacée seulement si une nouvelle version a été envoyée (sinon l'ancienne
# serait retirée sans rien à mettre à la place).
if [ -d /tmp/app ]; then
  rm -rf /opt/mycel/www/app.old
  if [ -d /opt/mycel/www/app ]; then mv /opt/mycel/www/app /opt/mycel/www/app.old; fi
  mv /tmp/app /opt/mycel/www/app
fi
chmod -R a+rX /opt/mycel/www
cd /opt/mycel
# Image Tor : Alpine et le paquet tor, construite ici (quelques secondes, sans compilation).
docker compose build tor
docker compose -f compose.yaml -f compose.tunnel.yaml up -d --no-build
docker restart mycel-caddy-1
rm -rf /tmp/mycel-gateway.tar.gz /tmp/mycel-node.tar.gz /tmp/mycel-deploy
docker ps --format '{{.Names}}  {{.Status}}'
# Adresse .onion (créée au premier démarrage du service Tor).
sleep 5
docker compose exec -T tor cat /var/lib/tor/mycel/hostname 2>/dev/null || echo "Adresse .onion pas encore prête : relancer « docker compose exec tor cat /var/lib/tor/mycel/hostname »"
echo "OK"
