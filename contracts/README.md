# Contrats Mycel

## `MycelDeposit.sol` : adresses de dépôt

Chaque dépôt reçoit une adresse neuve. C'est un clone EIP-1167 de `MycelDepositWallet`, créé par
`MycelDepositFactory` à une adresse calculée à l'avance (CREATE2). L'utilisateur peut payer
l'adresse avant qu'elle n'existe sur la blockchain.

- **Les fonds ne peuvent aller qu'au collecteur.** Il est fixé dans le code de l'implémentation
  (`immutable`) au déploiement de la fabrique. Ni Mycel, ni personne d'autre ne peut les envoyer
  ailleurs.
- **N'importe qui peut balayer** (`sweep`, `sweepMany`, `flush`) : comme les fonds vont toujours
  au collecteur, la clé qui paie le gas n'a aucun pouvoir sur eux.
- Pas de propriétaire, pas de mise à jour, pas de pause. Pour changer de collecteur, on déploie
  une nouvelle fabrique.
- La passerelle calcule les mêmes adresses (`services/mycel-gateway/src/invoices.rs`). Les deux
  côtés partagent un vecteur de test, vérifié aussi avec le keccak d'un nœud Ethereum.

Déploiement prévu : Ethereum (USDC) et Robinhood Chain (USDG). Les adresses de fabrique vont dans
`MYCEL_DEPOSIT_FACTORY_ETHEREUM` et `MYCEL_DEPOSIT_FACTORY_ROBINHOOD`.

## `MycelAutoRefill.sol` : recharge automatique (option)

Pour qui veut que son solde se recharge seul, sans signer à chaque fois. L'utilisateur fixe ses
règles (`setRule` : jeton, montant par recharge, plafond par période, délai minimal) et autorise le
contrat à dépenser son USDC. Sous son seuil, l'opérateur de Mycel déclenche `pull`.

- **Les fonds ne vont qu'à une adresse de dépôt de la fabrique, calculée par le contrat** à
  partir du wallet de l'utilisateur et d'un compteur qui ne repart jamais de zéro
  (`nextDepositAddress`). L'opérateur ne choisit pas la destination : même avec sa clé, on ne
  peut pas diriger les fonds vers un devis de son propre compte. La passerelle lit cette adresse
  d'avance et crée le devis correspondant pour le compte de l'utilisateur ; la recharge suit
  ensuite le parcours habituel (crédit, puis balayage).
- **Les limites tiennent même si la clé de l'opérateur est volée** : jamais plus que `maxPerPull`
  par recharge, ni plus d'une recharge par `minInterval` (au moins une heure), et au plus
  `periodCap` par fenêtre de `period` (au moins un jour). Les fenêtres sont fixes : à la jonction
  de deux fenêtres, deux recharges rapprochées peuvent totaliser jusqu'à 2 × `periodCap`.
  Baisser ses limites ne rouvre pas de crédit.
- **L'utilisateur arrête tout quand il veut** : `revoke`, ou en retirant l'autorisation du jeton.
- Pas de propriétaire, pas de mise à jour, pas de pause.
- **Vie privée** : la règle est publique sur la blockchain (on voit que ce wallet utilise la
  recharge automatique de Mycel). C'est pourquoi l'option est facultative ; par défaut, l'app
  propose une recharge en un clic.

**Déployé le 1er déc. 2026 sur Ethereum : `0x9bb13582a72aD085B4417993859FfB9d58525b64`** (opérateur et
fabrique vérifiés sur la blockchain). La passerelle l'utilise avec `MYCEL_AUTOREFILL_ETHEREUM`.

Déploiement (Ethereum), avec l'opérateur = portefeuille chaud et la fabrique Ethereum :

```sh
forge create src/MycelAutoRefill.sol:MycelAutoRefill --broadcast --interactive   --rpc-url https://ethereum-rpc.publicnode.com   --constructor-args 0x47Fb2cb81c3090D3A08414da3086558ad1750370 0x3cE605EA8eabE89df55113A040A7Dd1A779a115A
```

## Déployer (toi, depuis ton PC)

Le collecteur est le **portefeuille chaud** (`0x47Fb…0370`). Le déploiement coûte quelques centimes de
gas ; il faut un peu d'ETH sur l'adresse qui déploie. `--interactive` demande la clé privée sans
l'afficher ni l'écrire nulle part.

```sh
cd contracts
# Ethereum (USDC)
forge create src/MycelDeposit.sol:MycelDepositFactory --broadcast --interactive   --rpc-url https://ethereum-rpc.publicnode.com   --constructor-args 0x47Fb2cb81c3090D3A08414da3086558ad1750370
# Robinhood Chain (USDG)
forge create src/MycelDeposit.sol:MycelDepositFactory --broadcast --interactive   --rpc-url https://rpc.mainnet.chain.robinhood.com   --constructor-args 0x47Fb2cb81c3090D3A08414da3086558ad1750370
```

Chaque commande affiche « Deployed to: 0x… » : ce sont `MYCEL_DEPOSIT_FACTORY_ETHEREUM` et
`MYCEL_DEPOSIT_FACTORY_ROBINHOOD`. Au démarrage, la passerelle vérifie que chaque fabrique envoie bien
au portefeuille chaud, et refuse de démarrer sinon.

## Compiler et tester

Avec [Foundry](https://book.getfoundry.sh) :

```sh
cd contracts
forge install foundry-rs/forge-std --no-git
forge test -vv
```

Avant d'y mettre de vrais fonds : audit externe, et déploiement d'essai sur un réseau de test.
