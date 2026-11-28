// SPDX-License-Identifier: AGPL-3.0-or-later
pragma solidity 0.8.30;

/// @notice Le strict nécessaire d'un jeton ERC-20.
interface IERC20 {
    function balanceOf(address owner) external view returns (uint256);
    function transfer(address to, uint256 amount) external returns (bool);
}

/// @title Adresse de dépôt Mycel
/// @notice Chaque dépôt reçoit sa propre adresse : un clone EIP-1167 de ce contrat, créé à une
/// adresse calculée à l'avance (CREATE2). Tant que personne n'y a touché, l'adresse n'existe que
/// sur le papier, et l'utilisateur peut déjà y envoyer ses fonds.
/// @dev Le collecteur est inscrit dans le code de l'implémentation (`immutable`) : il n'existe
/// aucun moyen d'envoyer les fonds ailleurs, ni pour Mycel, ni pour la personne qui appelle
/// `flush`. C'est pourquoi `flush` peut être appelé par n'importe qui.
contract MycelDepositWallet {
    address public immutable collector;

    event Flushed(address indexed token, uint256 amount);

    error ZeroCollector();
    error TransferFailed();

    constructor(address collector_) {
        if (collector_ == address(0)) revert ZeroCollector();
        collector = collector_;
    }

    /// @notice Envoie tout le solde de `token` au collecteur.
    function flush(address token) external returns (uint256 amount) {
        amount = IERC20(token).balanceOf(address(this));
        if (amount != 0) {
            // Appel bas niveau : accepte les jetons qui ne renvoient rien, refuse un `false`.
            (bool ok, bytes memory ret) =
                token.call(abi.encodeCall(IERC20.transfer, (collector, amount)));
            if (!ok || (ret.length != 0 && !abi.decode(ret, (bool)))) revert TransferFailed();
        }
        emit Flushed(token, amount);
    }

    /// @notice Envoie l'ETH reçu par erreur au collecteur.
    function flushNative() external returns (uint256 amount) {
        amount = address(this).balance;
        if (amount != 0) {
            (bool ok,) = collector.call{value: amount}("");
            if (!ok) revert TransferFailed();
        }
        emit Flushed(address(0), amount);
    }

    receive() external payable {}
}

/// @title Fabrique des adresses de dépôt Mycel
/// @notice Calcule et crée les adresses de dépôt. Ne garde jamais de fonds.
contract MycelDepositFactory {
    /// @notice L'implémentation commune à toutes les adresses de dépôt.
    address public immutable implementation;

    event Swept(bytes32 indexed salt, address indexed wallet, address indexed token, uint256 amount);

    error DeployFailed();

    constructor(address collector) {
        implementation = address(new MycelDepositWallet(collector));
    }

    /// @notice Code de création d'un clone EIP-1167 de l'implémentation (55 octets).
    function cloneCode() public view returns (bytes memory) {
        return abi.encodePacked(
            hex"3d602d80600a3d3981f3363d3d373d3d3d363d73",
            implementation,
            hex"5af43d82803e903d91602b57fd5bf3"
        );
    }

    /// @notice Adresse de dépôt pour `salt`, qu'elle soit déjà créée ou non.
    function addressOf(bytes32 salt) public view returns (address) {
        bytes32 h = keccak256(abi.encodePacked(bytes1(0xff), address(this), salt, keccak256(cloneCode())));
        return address(uint160(uint256(h)));
    }

    /// @notice Crée l'adresse de dépôt si besoin, puis envoie son solde de `token` au collecteur.
    function sweep(bytes32 salt, address token) public returns (uint256 amount) {
        address wallet = _deploy(salt);
        amount = MycelDepositWallet(payable(wallet)).flush(token);
        emit Swept(salt, wallet, token, amount);
    }

    /// @notice Plusieurs adresses du même jeton en une transaction.
    function sweepMany(bytes32[] calldata salts, address token) external returns (uint256 total) {
        for (uint256 i; i < salts.length; ++i) {
            total += sweep(salts[i], token);
        }
    }

    function _deploy(bytes32 salt) internal returns (address wallet) {
        wallet = addressOf(salt);
        if (wallet.code.length != 0) return wallet;
        bytes memory code = cloneCode();
        address created;
        assembly ("memory-safe") {
            created := create2(0, add(code, 0x20), mload(code), salt)
        }
        if (created != wallet) revert DeployFailed();
    }
}
