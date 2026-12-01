#!/bin/sh
# Mise à jour Mycel : passerelle (image), configuration, application web.
set -eu
gunzip -c /tmp/mycel-gateway.tar.gz | docker load
cd /tmp/mycel-deploy
install -m 0644 compose.yaml compose.tunnel.yaml Caddyfile /opt/mycel/
rm -rf /opt/mycel/www/app.old
[ -d /opt/mycel/www/app ] && mv /opt/mycel/www/app /opt/mycel/www/app.old
mv /tmp/app /opt/mycel/www/app
chmod -R a+rX /opt/mycel/www
cd /opt/mycel
docker compose -f compose.yaml -f compose.tunnel.yaml up -d --no-build
docker restart mycel-caddy-1
rm -rf /tmp/mycel-gateway.tar.gz /tmp/mycel-deploy
docker ps --format '{{.Names}}  {{.Status}}'
echo "OK"
