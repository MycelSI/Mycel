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
