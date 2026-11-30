// SPDX-License-Identifier: AGPL-3.0-or-later
pragma solidity 0.8.30;

/// @notice Le strict nécessaire d'un jeton ERC-20.
interface IERC20Pull {
    function transferFrom(address from, address to, uint256 amount) external returns (bool);
}

/// @notice La fabrique des adresses de dépôt Mycel (voir `MycelDeposit.sol`).
interface IDepositFactory {
    function addressOf(bytes32 salt) external view returns (address);
}

/// @title Recharge automatique Mycel
/// @notice Option pour qui veut que son solde Mycel se recharge seul, sans signer à chaque fois.
/// L'utilisateur fixe ses propres règles (jeton, montant par recharge, plafond par période,
/// délai minimal entre deux recharges) et autorise ce contrat à dépenser son jeton. Quand son
/// solde baisse, l'opérateur de Mycel déclenche une recharge, dans ces règles seulement.
/// @dev Garanties, même si la clé de l'opérateur était volée :
/// - les fonds ne vont qu'à une adresse de dépôt de la fabrique Mycel, **calculée par le
///   contrat** à partir de l'utilisateur et d'un compteur (`nextSalt`) : l'opérateur ne choisit
///   pas la destination, et ne peut donc pas diriger les fonds vers un devis de son propre compte ;
/// - jamais plus que `maxPerPull` par recharge, ni plus souvent que `minInterval` ;
/// - jamais plus que `periodCap` par fenêtre de `period`. Les fenêtres sont fixes : à la jonction
///   de deux fenêtres, deux recharges proches peuvent totaliser jusqu'à 2 × `periodCap` ;
/// - l'utilisateur arrête tout quand il veut (`revoke`, ou en retirant l'autorisation du jeton).
/// Pas de propriétaire, pas de mise à jour, pas de pause : pour changer d'opérateur ou de
/// fabrique, on déploie un nouveau contrat.
/// Vie privée : une règle est publique sur la blockchain (on voit que ce wallet utilise la
/// recharge automatique de Mycel). C'est le prix de l'automatisme ; l'option est facultative.
contract MycelAutoRefill {
    struct Rule {
        address token;
        uint64 period;
        uint64 minInterval;
        uint128 maxPerPull;
        uint128 periodCap;
        uint64 periodStart;
        uint64 lastPull;
        uint128 spentInPeriod;
    }

    /// @notice Seule adresse autorisée à déclencher une recharge.
    address public immutable operator;
    /// @notice Fabrique dont les adresses de dépôt sont les seules destinations possibles.
    IDepositFactory public immutable factory;

    /// @notice Règle de chaque utilisateur (aucune si `token` est nul).
    mapping(address user => Rule) public rules;
    /// @notice Recharges déjà faites par utilisateur. Jamais remis à zéro (même après `revoke`) :
    /// chaque recharge a sa propre adresse de dépôt.
    mapping(address user => uint256) public pulls;

    /// @notice Délai minimal imposé entre deux recharges, quoi que l'utilisateur demande.
    uint64 public constant MIN_INTERVAL_FLOOR = 1 hours;
    /// @notice Période la plus courte acceptée pour le plafond.
    uint64 public constant MIN_PERIOD = 1 days;

    event RuleSet(
        address indexed user,
        address indexed token,
        uint256 maxPerPull,
        uint256 periodCap,
        uint64 period,
        uint64 minInterval
    );
    event Revoked(address indexed user);
    event Pulled(address indexed user, address indexed depositAddress, bytes32 salt, uint256 amount);

    error NotOperator();
    error NoRule();
    error BadRule();
    error TooSoon();
    error OverPerPull();
    error OverPeriodCap();
    error TransferFailed();
    error ZeroAddress();

    constructor(address operator_, IDepositFactory factory_) {
        if (operator_ == address(0) || address(factory_) == address(0)) revert ZeroAddress();
        operator = operator_;
        factory = factory_;
    }

    /// @notice Fixe (ou remplace) la règle de l'appelant. Remet le plafond de la période à zéro
    /// seulement si le jeton change : baisser ses limites ne rouvre pas de crédit.
    function setRule(address token, uint128 maxPerPull, uint128 periodCap, uint64 period, uint64 minInterval) external {
        if (
            token == address(0) || maxPerPull == 0 || periodCap < maxPerPull || period < MIN_PERIOD
                || minInterval < MIN_INTERVAL_FLOOR
        ) revert BadRule();
        Rule storage r = rules[msg.sender];
        if (r.token != token) {
            r.periodStart = uint64(block.timestamp);
            r.spentInPeriod = 0;
            r.lastPull = 0;
        }
        r.token = token;
        r.maxPerPull = maxPerPull;
        r.periodCap = periodCap;
        r.period = period;
        r.minInterval = minInterval;
        emit RuleSet(msg.sender, token, maxPerPull, periodCap, period, minInterval);
    }

    /// @notice Arrête la recharge automatique de l'appelant.
    function revoke() external {
        delete rules[msg.sender];
        emit Revoked(msg.sender);
    }

    /// @notice Ce que l'opérateur peut encore prélever maintenant pour `user`.
    function available(address user) external view returns (uint256) {
        Rule memory r = rules[user];
        if (r.token == address(0)) return 0;
        if (r.lastPull != 0 && block.timestamp < uint256(r.lastPull) + r.minInterval) return 0;
        uint256 spent = block.timestamp >= uint256(r.periodStart) + r.period ? 0 : r.spentInPeriod;
        // Plafond baissé sous ce qui a déjà été pris cette période : plus rien.
        if (spent >= r.periodCap) return 0;
        uint256 left = r.periodCap - spent;
        return left < r.maxPerPull ? left : r.maxPerPull;
    }

    /// @notice Sel de la prochaine recharge de `user` : la passerelle crée d'avance le devis
    /// correspondant, pour le compte de cet utilisateur.
    function nextSalt(address user) public view returns (bytes32) {
        return keccak256(abi.encode(address(this), user, pulls[user]));
    }

    /// @notice Adresse de dépôt de la prochaine recharge de `user`.
    function nextDepositAddress(address user) external view returns (address) {
        return factory.addressOf(nextSalt(user));
    }

    /// @notice Recharge : prélève `amount` du jeton de `user` vers l'adresse de dépôt de sa
    /// prochaine recharge (`nextDepositAddress`).
    function pull(address user, uint256 amount) external {
        if (msg.sender != operator) revert NotOperator();
        Rule storage r = rules[user];
        if (r.token == address(0)) revert NoRule();
        if (amount == 0 || amount > r.maxPerPull) revert OverPerPull();
        if (r.lastPull != 0 && block.timestamp < uint256(r.lastPull) + r.minInterval) revert TooSoon();
        if (block.timestamp >= uint256(r.periodStart) + r.period) {
            r.periodStart = uint64(block.timestamp);
            r.spentInPeriod = 0;
        }
        if (uint256(r.spentInPeriod) + amount > r.periodCap) revert OverPeriodCap();
        // Effets avant l'appel externe.
        r.spentInPeriod += uint128(amount);
        r.lastPull = uint64(block.timestamp);
        bytes32 salt = nextSalt(user);
        pulls[user] += 1;

        address to = factory.addressOf(salt);
        (bool ok, bytes memory ret) = r.token.call(abi.encodeCall(IERC20Pull.transferFrom, (user, to, amount)));
        if (!ok || (ret.length != 0 && !abi.decode(ret, (bool)))) revert TransferFailed();
        emit Pulled(user, to, salt, amount);
    }
}
