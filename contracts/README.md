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

## Compiler et tester

Avec [Foundry](https://book.getfoundry.sh) :

```sh
cd contracts
forge install foundry-rs/forge-std --no-git
forge test -vv
```

Avant d'y mettre de vrais fonds : audit externe, et déploiement d'essai sur un réseau de test.
