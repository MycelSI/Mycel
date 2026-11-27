# Déployer la passerelle Mycel sur un VPS (Ubuntu 24.04)

Deux modes :
- **Tunnel (sans domaine)** : la passerelle n'est pas exposée sur Internet. On la teste depuis son PC par un tunnel SSH.
- **Production (avec domaine)** : Caddy publie la passerelle en HTTPS, avec un certificat Let's Encrypt automatique.

## 1. Préparer le VPS (une seule fois)
Depuis ton PC :
```sh
scp deploy/setup-vps.sh root@IP_DU_VPS:/root/
ssh root@IP_DU_VPS "bash /root/setup-vps.sh"
```
Ce script installe Docker, crée l'utilisateur `mycel`, active les mises à jour de sécurité automatiques et ouvre seulement les ports 22, 80 et 443 dans le pare-feu.

## 2. Récupérer le code (dépôt privé : clé de déploiement)
Sur le VPS, en tant que `mycel` :
```sh
sudo -iu mycel
ssh-keygen -t ed25519 -N "" -f ~/.ssh/mycel_deploy
cat ~/.ssh/mycel_deploy.pub
```
Sur GitHub, ouvre **MycelSI/Mycel → Settings → Deploy keys → Add deploy key**, colle la clé et laisse « Allow write access » **décoché** (lecture seule). Ensuite :
```sh
cat >> ~/.ssh/config <<'EOF'
Host github.com
  IdentityFile ~/.ssh/mycel_deploy
EOF
git clone git@github.com:MycelSI/Mycel.git ~/Mycel
```
Quand le dépôt sera public, un simple `git clone https://github.com/MycelSI/Mycel.git` suffira.

## 3. Les secrets
```sh
cd ~/Mycel/deploy
cp .env.example .env
chmod 600 .env
nano .env        # CHUTES_API_KEY, MYCEL_TEST_TOKENS ; MYCEL_DOMAIN vide pour l'instant
```

## 4a. Lancer en mode tunnel (sans domaine)
Sur le VPS :
```sh
cd ~/Mycel/deploy
docker compose -f compose.yaml -f compose.tunnel.yaml up -d --build gateway
```
Sur ton PC, ouvre le tunnel et laisse ce terminal ouvert :
```sh
ssh -N -L 8080:127.0.0.1:8080 mycel@IP_DU_VPS
```
Dans un autre terminal, avec `MYCEL_GATEWAY_URL=http://127.0.0.1:8080` dans ton `.env` :
```sh
cargo run -p mycel-cli -- chat Qwen/Qwen3.6-27B-TEE "Bonjour"
```
Le trafic passe par le tunnel SSH chiffré jusqu'au VPS, puis par la passerelle jusqu'à Chutes.

## 4b. Passer en production (avec domaine)
1. Chez ton registraire, crée un enregistrement **A** (et **AAAA** pour l'IPv6) : `api.ton-domaine` → IP du VPS.
2. Dans `deploy/.env` : `MYCEL_DOMAIN=api.ton-domaine`.
3. Sur le VPS :
   ```sh
   cd ~/Mycel/deploy
   docker compose down
   docker compose up -d --build
   ```
4. Sur ton PC : `MYCEL_GATEWAY_URL=https://api.ton-domaine`.

Caddy obtient le certificat tout seul au premier démarrage.

## Mettre à jour
```sh
cd ~/Mycel && git pull && cd deploy && docker compose up -d --build
# en mode tunnel : ajoute -f compose.yaml -f compose.tunnel.yaml ... gateway
```

## Vie privée
- La passerelle n'écrit qu'une ligne au démarrage. Aucun journal par requête.
- Caddy n'a pas de journal d'accès. Ses journaux d'erreur sont filtrés : pas d'IP, de port, d'en-têtes ni de chemin.
- Caddy ne transmet pas l'IP du client à la passerelle.
- Note : Docker contourne `ufw` pour les ports qu'il publie. Seul Caddy publie des ports (80 et 443, voulus publics) ; en mode tunnel, la passerelle n'écoute que sur 127.0.0.1.
