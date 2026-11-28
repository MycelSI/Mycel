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
- Stock de nonces partagé entre clients, limites de débit Chutes respectées.
- Chemins et en-têtes en liste blanche : ce n'est pas un proxy ouvert.

Variables d'environnement (dans `.env` à la racine) :

| Variable | Rôle |
|---|---|
| `CHUTES_API_KEY` | clé API Chutes, utilisée seulement par la passerelle |
| `MYCEL_TEST_TOKENS` | facultatif : comptes de test ouverts au démarrage, séparés par des virgules, 32 caractères minimum |
| `MYCEL_ADMIN_TOKEN` | facultatif : ouvre les points d'entrée d'admin, 32 caractères minimum |
| `MYCEL_DATA_DIR` | dossier de la base des soldes (SQLite), `/data` dans Docker |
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
