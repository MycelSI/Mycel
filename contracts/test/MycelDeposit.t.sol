// SPDX-License-Identifier: AGPL-3.0-or-later
pragma solidity 0.8.30;

import {Test} from "forge-std/Test.sol";
import {MycelDepositFactory, MycelDepositWallet} from "../src/MycelDeposit.sol";

/// Jeton minimal à 6 décimales, comme l'USDC et l'USDG.
contract MockUSD {
    mapping(address => uint256) public balanceOf;

    function mint(address to, uint256 amount) external {
        balanceOf[to] += amount;
    }

    function transfer(address to, uint256 amount) external returns (bool) {
        balanceOf[msg.sender] -= amount;
        balanceOf[to] += amount;
        return true;
    }
}

/// Jeton qui renvoie `false` au lieu d'échouer.
contract FalseToken {
    function balanceOf(address) external pure returns (uint256) {
        return 1;
    }

    function transfer(address, uint256) external pure returns (bool) {
        return false;
    }
}

contract MycelDepositTest is Test {
    address constant COLLECTOR = address(0xC011EC7);
    MycelDepositFactory factory;
    MockUSD usd;

    function setUp() public {
        factory = new MycelDepositFactory(COLLECTOR);
        usd = new MockUSD();
    }

    function test_fundsSentBeforeDeploymentReachTheCollector() public {
        bytes32 salt = keccak256("dépôt 1");
        address predicted = factory.addressOf(salt);
        assertEq(predicted.code.length, 0);
        // L'utilisateur paie l'adresse avant qu'elle n'existe.
        usd.mint(predicted, 101_300_000);
        // N'importe qui peut balayer : les fonds ne vont qu'au collecteur.
        vm.prank(address(0xBAD));
        uint256 amount = factory.sweep(salt, address(usd));
        assertEq(amount, 101_300_000);
        assertEq(usd.balanceOf(COLLECTOR), 101_300_000);
        assertEq(usd.balanceOf(predicted), 0);
        assertGt(predicted.code.length, 0);
    }

    function test_addressIsReusableAfterDeployment() public {
        bytes32 salt = keccak256("dépôt 2");
        address a = factory.addressOf(salt);
        usd.mint(a, 5);
        factory.sweep(salt, address(usd));
        // Un second envoi à la même adresse est aussi récupéré.
        usd.mint(a, 7);
        assertEq(factory.sweep(salt, address(usd)), 7);
        assertEq(usd.balanceOf(COLLECTOR), 12);
    }

    function test_walletCanBeFlushedDirectlyButOnlyToCollector() public {
        bytes32 salt = keccak256("dépôt 3");
        address a = factory.addressOf(salt);
        factory.sweep(salt, address(usd));
        usd.mint(a, 42);
        vm.prank(address(0xBAD));
        MycelDepositWallet(payable(a)).flush(address(usd));
        assertEq(usd.balanceOf(COLLECTOR), 42);
        assertEq(MycelDepositWallet(payable(a)).collector(), COLLECTOR);
    }

    function test_nativeEthSentByMistakeIsRecovered() public {
        bytes32 salt = keccak256("dépôt 4");
        address a = factory.addressOf(salt);
        vm.deal(a, 1 ether);
        factory.sweep(salt, address(usd));
        MycelDepositWallet(payable(a)).flushNative();
        assertEq(COLLECTOR.balance, 1 ether);
    }

    function test_sweepMany() public {
        bytes32[] memory salts = new bytes32[](3);
        for (uint256 i; i < 3; ++i) {
            salts[i] = bytes32(i + 1);
            usd.mint(factory.addressOf(salts[i]), 10 * (i + 1));
        }
        assertEq(factory.sweepMany(salts, address(usd)), 60);
        assertEq(usd.balanceOf(COLLECTOR), 60);
    }

    function test_tokenReturningFalseReverts() public {
        FalseToken bad = new FalseToken();
        vm.expectRevert(MycelDepositWallet.TransferFailed.selector);
        factory.sweep(bytes32(uint256(9)), address(bad));
    }

    function test_zeroCollectorRejected() public {
        vm.expectRevert(MycelDepositWallet.ZeroCollector.selector);
        new MycelDepositFactory(address(0));
    }

    /// Vecteur partagé avec la passerelle (`deposit_address_vector` dans invoices.rs).
    function test_addressVector() public pure {
        address factoryAddr = 0x1111111111111111111111111111111111111111;
        address impl = 0x2222222222222222222222222222222222222222;
        bytes memory code = abi.encodePacked(
            hex"3d602d80600a3d3981f3363d3d373d3d3d363d73", impl, hex"5af43d82803e903d91602b57fd5bf3"
        );
        bytes32 salt = bytes32(uint256(0xabc));
        address got = address(
            uint160(uint256(keccak256(abi.encodePacked(bytes1(0xff), factoryAddr, salt, keccak256(code)))))
        );
        // Même valeur que la passerelle, vérifiée aussi avec le keccak d'un nœud Ethereum.
        assertEq(got, 0xd4E5293552fa161181AFe657C9F3D3597938F2D2);
    }
}
