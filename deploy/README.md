# Déployer la passerelle Mycel sur un VPS (Ubuntu 24.04 ou 26.04)

Deux modes :
- **Tunnel (sans domaine)** : la passerelle n'est pas exposée sur Internet. On l'utilise depuis son PC par un tunnel SSH.
- **Production (avec domaine)** : Caddy publie la passerelle en HTTPS, avec un certificat Let's Encrypt automatique.

L'image est **construite sur le PC puis envoyée au VPS**. Ça évite de compiler du Rust sur un petit serveur, et le VPS n'a pas besoin d'accéder au dépôt.

Dans les exemples, `mycel-vps` est un raccourci défini dans `~/.ssh/config` (hôte, port, utilisateur, clé).

## 1. Préparer le VPS (une seule fois)
```sh
scp deploy/setup-vps.sh mycel-vps:~/
ssh mycel-vps "sudo bash ~/setup-vps.sh PORT_SSH && rm ~/setup-vps.sh"
```
Le script installe seulement Docker et crée `/opt/mycel`, accessible à root seulement. Il ne fait **pas** de mise à jour complète du système et ne modifie pas les règles existantes du pare-feu, ce qui le rend sûr sur un serveur qui fait déjà tourner d'autres services. **Donne le bon port SSH**, sinon tu risques de perdre l'accès au serveur.

## 2. Envoyer l'image et la configuration (depuis le PC)
```sh
cd deploy
CHUTES_API_KEY=x MYCEL_TEST_TOKENS=x docker compose build gateway
docker save mycel-gateway:latest | gzip | ssh mycel-vps "gunzip | sudo docker load"
scp compose.yaml compose.tunnel.yaml Caddyfile mycel-vps:/tmp/
ssh mycel-vps "cd /tmp && sudo install -m 0644 compose.yaml compose.tunnel.yaml Caddyfile /opt/mycel/ && rm compose.yaml compose.tunnel.yaml Caddyfile"
```

## 3. Les secrets (une seule fois, ou quand une clé change)
Le fichier `/opt/mycel/.env` contient `CHUTES_API_KEY`, `MYCEL_TEST_TOKENS` (facultatif), `MYCEL_ADMIN_TOKEN` et `MYCEL_DOMAIN` (voir `.env.example`). Il doit être en `chmod 600` et appartenir à root :
```sh
ssh mycel-vps "sudo sh -c 'umask 077 && nano /opt/mycel/.env'"
```

## 4a. Lancer en mode tunnel (sans domaine)
```sh
ssh mycel-vps "sudo sh -c 'cd /opt/mycel && docker compose -f compose.yaml -f compose.tunnel.yaml up -d --no-build gateway'"
```
Sur le PC, ouvre le tunnel et laisse ce terminal ouvert :
```sh
ssh -N -L 8080:127.0.0.1:8080 mycel-vps
```
Puis, avec `MYCEL_GATEWAY_URL=http://127.0.0.1:8080` dans ton `.env` :
```sh
cargo run -p mycel-cli -- chat Qwen/Qwen3.6-27B-TEE "Bonjour"
```

## 4b. Passer en production (avec domaine)
1. Chez ton registraire, crée un enregistrement **A** (et **AAAA** pour l'IPv6) : `api.ton-domaine` → IP du VPS.
2. Ouvre 80 et 443 : `ssh mycel-vps "sudo ufw allow 80/tcp && sudo ufw allow 443/tcp && sudo ufw allow 443/udp"`.
3. Mets `MYCEL_DOMAIN=api.ton-domaine` dans `/opt/mycel/.env`.
4. Relance sans le mode tunnel :
   ```sh
   ssh mycel-vps "sudo sh -c 'cd /opt/mycel && docker compose -f compose.yaml -f compose.tunnel.yaml down && docker compose up -d --no-build'"
   ```
5. Sur le PC : `MYCEL_GATEWAY_URL=https://api.ton-domaine`.

Caddy obtient le certificat tout seul au premier démarrage.

## Sites statiques (landing et application)
Caddy sert trois adresses : `mycels.xyz` (landing), `app.mycels.xyz` (application) et
`api.mycels.xyz` (passerelle). Les deux sites sont construits sur le PC puis copiés dans
`/opt/mycel/www/landing` et `/opt/mycel/www/app` :
```sh
cd apps/landing && npm ci && npm run build
tar czf - -C dist . | ssh mycel-vps "rm -rf /tmp/landing && mkdir /tmp/landing && tar xzf - -C /tmp/landing"
ssh -t mycel-vps "sudo sh -c 'rm -rf /opt/mycel/www/landing && mv /tmp/landing /opt/mycel/www/landing && chmod -R a+rX /opt/mycel/www'"
```
Les pages d'admin (`/mycel/admin/*`) ne sont pas joignables depuis Internet (Caddy répond 404) :
on y accède par le tunnel SSH, `ssh -N -L 8080:127.0.0.1:8080 mycel-vps`, puis `http://127.0.0.1:8080`.

Après un changement du `Caddyfile`, **redémarrer** Caddy (`docker restart mycel-caddy-1`) : le
fichier est monté seul, et un fichier remplacé n'est pas vu par un simple `caddy reload`.

Lancement de tout (Caddy + passerelle, qui garde aussi son port local 127.0.0.1:8080 pour
l'admin) :
```sh
ssh -t mycel-vps "sudo sh -c 'cd /opt/mycel && docker compose -f compose.yaml -f compose.tunnel.yaml up -d'"
```

## Mettre à jour
Refais l'étape 2, puis relance la même commande qu'à l'étape 4a ou 4b.

## Vie privée
- La passerelle n'écrit qu'une ligne au démarrage. Aucun journal par requête.
- Caddy n'a pas de journal d'accès. Ses journaux d'erreur sont filtrés : pas d'IP, de port, d'en-têtes ni de chemin.
- Caddy ne transmet pas l'IP du client à la passerelle.
- Docker contourne `ufw` pour les ports qu'il publie. Seul Caddy publie des ports (80 et 443, voulus publics). En mode tunnel, la passerelle n'écoute que sur 127.0.0.1.
