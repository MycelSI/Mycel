# services

Les services backend de Mycel. Chaque service Rust est une crate du workspace
(`members = ["crates/*", "services/*"]`).

## mycel-gateway

La passerelle relaie vers Chutes des requêtes **déjà chiffrées** par le client,
en y ajoutant la clé API Chutes, qui ne quitte jamais le serveur. Elle ne voit
que du chiffré et n'enregistre rien : ni journal par requête, ni adresse IP,
ni corps de requête.

- Comptes prépayés, identifiés par `SHA256(jeton)` (le jeton n'est jamais gardé).
  Chaque requête est débitée au prix Chutes × 2 (petits modèles) ou × 1,5 (gros).
  Sans solde, rien n'est envoyé ; si le solde s'épuise, la réponse est coupée.
- Chaque débit est partagé tout de suite : coût Chutes, puis la marge, dont 40 %
  pour la cagnotte des mineurs. Seuls les cumuls par jour sont gardés.
- La réponse est lue jusqu'au bout même si le client part : Chutes la facture en entier.
- À la fin de chaque réponse, le solde restant est annoncé en clair (`mycel_balance`),
  avec un drapeau `low` sous `MYCEL_LOW_BALANCE_USD` : c'est l'alerte de solde bas,
  affichée par l'application (pas d'email, puisqu'il n'y a pas de compte).
- Dépôts en USDC (Base), USDG et ETH (Ethereum) : le client paie la trésorerie, puis
  réclame le dépôt (`POST /mycel/deposit/evm`) avec le hash de la transaction, signé par
  l'adresse qui a payé. La passerelle relit tout sur la blockchain (confirmations,
  destinataire, montant, signataire) avant de créditer, une seule fois par transaction.
  L'ETH est converti au prix Chainlink, moins 1 %.
- Stock de nonces partagé entre clients, limites de débit Chutes respectées.
- Chemins et en-têtes en liste blanche : ce n'est pas un proxy ouvert.

Variables d'environnement (dans `.env` à la racine) :

| Variable | Rôle |
|---|---|
| `CHUTES_API_KEY` | clé API Chutes, utilisée seulement par la passerelle |
| `MYCEL_TEST_TOKENS` | facultatif : comptes de test ouverts au démarrage, séparés par des virgules, 32 caractères minimum |
| `MYCEL_ADMIN_TOKEN` | facultatif : ouvre les points d'entrée d'admin, 32 caractères minimum |
| `MYCEL_DATA_DIR` | dossier de la base des soldes (SQLite), `/data` dans Docker |
| `MYCEL_LOW_BALANCE_USD` | seuil de l'alerte de solde bas, 1 $ par défaut |
| `MYCEL_TREASURY_EVM` | facultatif : adresse qui reçoit les dépôts (sans elle, dépôts désactivés) |
| `MYCEL_RPC_BASE`, `MYCEL_RPC_ETHEREUM` | nœuds RPC, publicnode par défaut |
| `MYCEL_GATEWAY_ADDR` | adresse d'écoute, `0.0.0.0:8080` par défaut |

Créditer un compte de test (en attendant les dépôts) :

```sh
ID=$(printf %s "$MYCEL_TOKEN" | sha256sum | cut -c1-64)
curl -X POST http://127.0.0.1:8080/mycel/admin/credit   -H "Authorization: Bearer $MYCEL_ADMIN_TOKEN" -H 'content-type: application/json'   -d "{\"account\":\"$ID\",\"amount_usd\":5}"
curl http://127.0.0.1:8080/mycel/admin/epochs -H "Authorization: Bearer $MYCEL_ADMIN_TOKEN"
```

Lancer avec Docker, depuis la racine du dépôt :

```sh
docker compose up --build
```

Côté client, la CLI passe par la passerelle par défaut (`MYCEL_GATEWAY_URL`,
`MYCEL_TOKEN` dans `.env`) ; `mycel --direct …` appelle Chutes directement.

Côté client, la recharge se fait depuis un portefeuille dont la clé reste sur l'appareil :

```sh
mycel balance
mycel topup base:usdc 10          # ou ethereum:usdg, ethereum:eth
# Recharge automatique : sous 2 $, recharger de 10 $ en USDC sur Base.
MYCEL_WALLET_KEY=0x… MYCEL_AUTO_TOPUP=base:usdc:10 MYCEL_AUTO_TOPUP_BELOW=2 mycel chat …
```
