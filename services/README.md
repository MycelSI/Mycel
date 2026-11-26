# services

Les services backend de Mycel. Chaque service Rust est une crate du workspace
(`members = ["crates/*", "services/*"]`).

## mycel-gateway

La passerelle relaie vers Chutes des requêtes **déjà chiffrées** par le client,
en y ajoutant la clé API Chutes, qui ne quitte jamais le serveur. Elle ne voit
que du chiffré et n'enregistre rien : ni journal par requête, ni adresse IP,
ni corps de requête.

- Authentification par jeton de test (`MYCEL_TEST_TOKENS`), en attendant les crédits.
- Stock de nonces partagé entre clients, limites de débit Chutes respectées.
- Chemins et en-têtes en liste blanche : ce n'est pas un proxy ouvert.

Variables d'environnement (dans `.env` à la racine) :

| Variable | Rôle |
|---|---|
| `CHUTES_API_KEY` | clé API Chutes, utilisée seulement par la passerelle |
| `MYCEL_TEST_TOKENS` | jetons acceptés, séparés par des virgules, 32 caractères minimum |
| `MYCEL_GATEWAY_ADDR` | adresse d'écoute, `0.0.0.0:8080` par défaut |

Lancer avec Docker, depuis la racine du dépôt :

```sh
docker compose up --build
```

Côté client, la CLI passe par la passerelle par défaut (`MYCEL_GATEWAY_URL`,
`MYCEL_TOKEN` dans `.env`) ; `mycel --direct …` appelle Chutes directement.
