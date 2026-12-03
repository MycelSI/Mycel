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
- Chaque débit est partagé tout de suite : coût Chutes, puis la marge, dont 25 %
  pour la cagnotte des mineurs. Seuls les cumuls par jour sont gardés.
- La réponse est lue jusqu'au bout même si le client part : Chutes la facture en entier.
- À la fin de chaque réponse, le solde restant est annoncé en clair (`mycel_balance`),
  avec un drapeau `low` sous `MYCEL_LOW_BALANCE_USD` : c'est l'alerte de solde bas,
  affichée par l'application (pas d'email, puisqu'il n'y a pas de compte).
- Dépôts par adresse unique : USDC (Ethereum), USDG (Robinhood Chain), et ZEC ou XMR par
  un échange qui livre de l'USDC. Le client demande un devis (`POST /mycel/deposit/quote`),
  paie le montant exact à l'adresse neuve, et le crédit arrive après les confirmations.
  Pas de signature : le paiement peut venir de n'importe quel portefeuille ou plateforme.
  `GET /mycel/deposit/info` liste les moyens disponibles et les limites.
- **Crédits anonymes** (signatures aveugles RSA, RFC 9474) : le compte qui paie n'est pas
  celui qui discute. On retire du solde en jetons (`POST /mycel/credits/issue`) : la
  passerelle signe sans voir les jetons. On les dépose ensuite sur un compte neuf
  (`POST /mycel/credits/redeem`), créé à ce moment-là : la passerelle vérifie les jetons et
  note leur empreinte comme dépensée, sans pouvoir les relier au retrait. Valeurs en
  puissances de 2 centimes, une clé par valeur. Les clés sont dans `credit-keys.txt`, à côté
  de la base : **à sauvegarder avec elle** (perdues, les jetons en circulation ne valent plus
  rien) et à ne jamais publier (elles permettent de fabriquer des crédits). Leur empreinte
  (`GET /mycel/credits/keys`) est publiée, et le client refuse des clés différentes : la
  passerelle ne peut pas donner une clé à part à quelqu'un pour reconnaître ses jetons.
  Limites : la passerelle voit encore l'heure, le montant et l'adresse IP de chaque retrait
  et de chaque dépôt. Pour que le lien ne se refasse pas par là, l'application devra déposer
  plus tard et en montants ronds, et passer par Nym.
- Un nouvel utilisateur n'a besoin que d'un jeton aléatoire qu'il tire lui-même : le compte
  est créé par son premier crédit (dépôt payé ou jetons déposés).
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
| `MYCEL_RPC_ETHEREUM` | nœud RPC Ethereum, publicnode par défaut |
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
