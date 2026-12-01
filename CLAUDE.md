# Mycel — guide du projet

Ce fichier présente le projet à un nouveau développeur et à Claude Code, qui le lit automatiquement.
Il ne contient rien de confidentiel : le dépôt deviendra public (AGPL-3.0).

## Le projet en une phrase

Mycel est une IA que personne ne peut lire. Chaque message est chiffré sur l'appareil de l'utilisateur
pour **une seule machine** qui vient de prouver, avec du matériel Intel TDX et des GPU NVIDIA, qu'elle fait
tourner le logiciel officiel dans une enclave. Les modèles tournent chez **Chutes** (réseau Bittensor).
Mycel relaie le chiffré, facture l'usage et ne garde aucun journal par requête.

- Site : https://mycels.xyz · App : https://app.mycels.xyz · API : https://api.mycels.xyz
- Formulation juste aujourd'hui : *« Vos conversations sont chiffrées de bout en bout vers des enclaves
  matérielles vérifiées, qui font tourner un logiciel officiel : personne, pas même Mycel, ne peut les
  lire. »* **Ne jamais promettre « 100 % anonyme »** : l'anonymat réseau (Nym) n'est pas encore fait.

## Organisation du dépôt

```
crates/
  mycel-core/     cœur Rust : attestation (TDX, GPU, logiciel officiel, fraîcheur drand), chiffrement
                  E2EE post-quantique, client de la passerelle. Compile aussi en WebAssembly.
  mycel-web/      couche wasm-bindgen du cœur pour le navigateur (comptes, chat, crédits…)
  mycel-credits/  crédits anonymes : signatures aveugles RSA (RFC 9474)
  mycel-cli/      outil en ligne de commande `mycel` (tests, usage API)
services/
  mycel-gateway/  passerelle (axum) : relaie vers Chutes, facture, dépôts, trésorerie
apps/
  landing/        site vitrine (React + Vite)
  web/            application (React 19 + Vite + Tailwind 4), utilise le cœur en WASM
contracts/        Solidity (Foundry) : MycelDeposit (adresses de dépôt), MycelAutoRefill
deploy/           Docker Compose, Caddyfile, scripts du VPS
```

## Comment ça marche

### Un message
1. L'app choisit le modèle (le mode Auto devine le type de demande **sur l'appareil**).
2. Elle récupère via la passerelle la liste des machines (avec leurs nonces) et la **preuve partagée**
   (une preuve par modèle, renouvelée toutes les 5 min, dont le nonce dérive d'un tour **drand** récent).
3. Pour chaque machine : quote TDX vérifié (collatéral Intel via Phala PCCS), debug désactivé, nonce et clé
   E2EE liés au rapport, certificat TLS lié, GPU attestés par NVIDIA (relais `/mycel/nras/gpu`), et
   empreintes conformes à une image officielle publiée par Chutes (`measurements.rs`, liste prise **chez
   Chutes, jamais via la passerelle**).
4. **Règle d'or : on ne chiffre que vers une machine qui vient de passer toutes ces vérifications.** Au
   moindre échec, rien n'est envoyé.
5. Chiffrement ML-KEM-768 + ChaCha20-Poly1305, envoi en streaming via `/e2e/invoke`, réponse déchiffrée
   au fil de l'eau.
6. La passerelle compte l'usage **sans voir le contenu** (taille des morceaux chiffrés, `usage.rs`), puis
   rapproche chaque heure avec les chiffres de Chutes (`reconcile.rs`).

Optimisations de vitesse : les vérifications réussies sont gardées 10 min (la preuve partagée change toutes
les 5 min), l'envoi part dès la première machine vérifiée, l'app vérifie le modèle pendant la frappe
(`prepare`), et la passerelle garde un stock de nonces prêt pour les modèles récemment utilisés.

### Les comptes
Pas d'e-mail ni de mot de passe. Le secret est soit la **signature d'un message fixe par un wallet EVM**
(l'adresse n'est jamais envoyée à Mycel), soit une **phrase de 12 mots**. Les comptes en dérivent par HKDF :
- `pay/0` : le **compte de financement**, où arrivent les dépôts ;
- `chat/n` : le **compte de discussion**, qui paie les réponses et les clés d'API.

La passerelle ne connaît que l'empreinte SHA-256 de chaque jeton.

### L'argent
1. **Dépôt** : devis → adresse de dépôt **à usage unique** (CREATE2, `MycelDeposit`) → crédit sur le compte
   de financement après confirmations. Moyens de paiement : USDC Ethereum, USDG Robinhood Chain, et ZEC/XMR
   via un service d'échange qui livre de l'USDC.
2. **Passage au solde privé** : le compte de financement retire des **crédits anonymes** (signatures
   aveugles) que l'app dépose sur le compte de discussion. La passerelle ne peut pas relier les deux.
   Par défaut c'est automatique et instantané ; l'option « délai aléatoire » est plus privée.
3. **Trésorerie** (`executor.rs`) : après 24 h de grâce, les adresses de dépôt sont balayées vers le
   portefeuille chaud ; la part due à Chutes est convertie en TAO par lots et envoyée à Chutes.
4. **Recharge automatique** (facultative) : le wallet autorise `MycelAutoRefill` à prélever de l'USDC dans
   des limites qu'il fixe ; il se relie au compte de financement par une signature.

Adresses (Ethereum, publiques) :
- Fabrique de dépôts : `0x3cE605EA8eabE89df55113A040A7Dd1A779a115A` (même adresse sur Robinhood Chain)
- MycelAutoRefill : `0x9bb13582a72aD085B4417993859FfB9d58525b64`
- Portefeuille chaud (opérateur) : `0x47Fb2cb81c3090D3A08414da3086558ad1750370`

## API de la passerelle

Publique : `/health`, `/v1/models`, `/mycel/models`, `/mycel/deposit/info`, `/mycel/credits/keys`.
Avec un jeton (`Authorization: Bearer …`) : `/e2e/instances/{chute}`, `/mycel/attestation/{chute}`,
`/e2e/invoke`, `/mycel/usage`, `/mycel/free`, `/mycel/keys` (+ `/revoke`), `/mycel/account/delete`,
`/mycel/deposit/quote` (+ `/{id}`), `/mycel/credits/{issue,redeem}`, `/mycel/autorefill` (+ `/link`,
`/unlink`, `/pull`), `/mycel/nras/gpu`.
Admin (`/mycel/admin/*`) : **jamais depuis Internet** (Caddy répond 404), seulement par tunnel SSH.

Les clés d'API (`mk_…`) dépensent le solde du compte mais ne peuvent ni gérer les clés ni supprimer le
compte. Les messages devant être chiffrés pour une enclave, on passe par la CLI ou le cœur, pas par un
simple appel HTTP :

```sh
export MYCEL_GATEWAY_URL=https://api.mycels.xyz MYCEL_TOKEN=mk_…
mycel models
mycel chat moonshotai/Kimi-K2.6-TEE "Bonjour"
```

## Développer

```sh
cargo build && cargo test               # workspace Rust
cargo fmt --all && cargo clippy --workspace --all-targets
cd contracts && forge test              # contrats (Foundry, ~/.foundry/bin)
cd apps/web && npm install
npm run wasm                            # recompile le cœur en WASM (src/wasm/, non versionné)
npm run dev                             # http://127.0.0.1:5174
npm run build && npm run lint
```

La CI vérifie formatage, clippy, tests et build à chaque push. L'API n'autorise que l'origine
`https://app.mycels.xyz` (CORS) : une copie locale de l'app s'affiche, mais ne peut pas discuter.

## Déployer

Rien ne se compile sur le serveur. On construit sur le PC (`docker compose build gateway` dans `deploy/`,
`npm run build` dans `apps/web`), on dépose l'image et l'app dans `/tmp` du VPS, puis on lance
`deploy/update.sh` avec sudo (copié en `/tmp/mycel-deploy/run.sh`). Détails dans `deploy/README.md`.

## Règles du projet

- **Aucun journal par requête** dans la passerelle : une seule ligne au démarrage. Ne jamais ajouter de
  log contenant un jeton, une IP, un contenu ou un identifiant d'utilisateur.
- Ne jamais renvoyer au client le texte d'une erreur de Chutes (il concerne le compte Chutes de Mycel).
- Le contenu des réponses n'est jamais interprété comme du HTML dans l'app (`components/Markdown.tsx`).
- Les commits sont signés `Mycel <mycellrgh@proton.me>` (identité locale du dépôt), jamais une identité
  personnelle.
- Commentaires et messages de la CLI en français ; textes de l'app, du site et erreurs de l'API en anglais.
- Pas de secrets dans le dépôt (`.env`, clés, `credit-keys.txt`). `NOTES.md` est volontairement hors git.

## Pièges connus

- **WASM** : `std::time::SystemTime::now()` plante dans le navigateur. Utiliser `web_time`, y compris
  autour des bibliothèques (d'où `fetch` + `verify` au lieu de `fetch_and_verify` dans `attestation.rs`).
- **Git Bash sous Windows** réécrit les arguments qui commencent par `/` en chemins Windows
  (`MSYS_NO_PATHCONV=1` pour l'éviter).
- Les modèles qui « réfléchissent » (Kimi, GLM) n'affichent rien pendant leur réflexion : ça ressemble à
  un blocage.
- Une adresse de dépôt ne sert qu'une fois : un paiement envoyé après son expiration (et le délai de
  grâce) n'est plus crédité.

## Chantiers ouverts

Tests complets (app, API, CLI, recharge automatique), indicateur « Thinking… », audit sécurité et vie privée,
anonymat réseau (Nym dans l'app, appels Phala/NVIDIA via la passerelle, padding), passerelle dans une
enclave attestable, VPS dédié, builds reproductibles, audit externe des contrats, dépôt rendu public.
