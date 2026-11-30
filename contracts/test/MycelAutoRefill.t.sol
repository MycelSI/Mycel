// SPDX-License-Identifier: AGPL-3.0-or-later
pragma solidity 0.8.30;

import {Test} from "forge-std/Test.sol";
import {MycelAutoRefill, IDepositFactory} from "../src/MycelAutoRefill.sol";
import {MycelDepositFactory} from "../src/MycelDeposit.sol";

/// Jeton à 6 décimales avec autorisations, comme l'USDC.
contract MockUSDC {
    mapping(address => uint256) public balanceOf;
    mapping(address => mapping(address => uint256)) public allowance;

    function mint(address to, uint256 amount) external {
        balanceOf[to] += amount;
    }

    function approve(address spender, uint256 amount) external returns (bool) {
        allowance[msg.sender][spender] = amount;
        return true;
    }

    function transfer(address to, uint256 amount) external returns (bool) {
        balanceOf[msg.sender] -= amount;
        balanceOf[to] += amount;
        return true;
    }

    function transferFrom(address from, address to, uint256 amount) external returns (bool) {
        allowance[from][msg.sender] -= amount;
        balanceOf[from] -= amount;
        balanceOf[to] += amount;
        return true;
    }
}

contract MycelAutoRefillTest is Test {
    address constant COLLECTOR = address(0xC011EC7);
    address constant OPERATOR = address(0x0FE4);
    address constant USER = address(0xA11CE);
    uint256 constant USD = 1e6;

    MycelDepositFactory factory;
    MycelAutoRefill refill;
    MockUSDC usdc;

    function setUp() public {
        vm.warp(1_800_000_000);
        factory = new MycelDepositFactory(COLLECTOR);
        refill = new MycelAutoRefill(OPERATOR, IDepositFactory(address(factory)));
        usdc = new MockUSDC();
        usdc.mint(USER, 1000 * USD);
        vm.startPrank(USER);
        usdc.approve(address(refill), type(uint256).max);
        // 20 $ par recharge, 50 $ par mois, au plus une recharge par jour.
        refill.setRule(address(usdc), uint128(20 * USD), uint128(50 * USD), 30 days, 1 days);
        vm.stopPrank();
    }

    function test_operatorRefillsToADepositAddressThatReachesTheCollector() public {
        bytes32 salt = refill.nextSalt(USER);
        address deposit = refill.nextDepositAddress(USER);
        assertEq(deposit, factory.addressOf(salt));
        vm.prank(OPERATOR);
        refill.pull(USER, 20 * USD);
        assertEq(usdc.balanceOf(deposit), 20 * USD);
        // La suite est le parcours habituel : la passerelle crédite puis balaie.
        factory.sweep(salt, address(usdc));
        assertEq(usdc.balanceOf(COLLECTOR), 20 * USD);
    }

    function test_eachRefillHasItsOwnAddressEvenAfterRevoke() public {
        address first = refill.nextDepositAddress(USER);
        vm.prank(OPERATOR);
        refill.pull(USER, 20 * USD);
        address second = refill.nextDepositAddress(USER);
        assertTrue(second != first);
        // Arrêt puis reprise : le compteur ne repart pas de zéro, pas de réutilisation.
        vm.startPrank(USER);
        refill.revoke();
        refill.setRule(address(usdc), uint128(20 * USD), uint128(50 * USD), 30 days, 1 days);
        vm.stopPrank();
        assertEq(refill.nextDepositAddress(USER), second);
        // Une autre personne n'a jamais les mêmes adresses.
        assertTrue(refill.nextDepositAddress(address(0xB0B)) != first);
    }

    function test_onlyTheOperatorCanPull() public {
        vm.prank(address(0xBAD));
        vm.expectRevert(MycelAutoRefill.NotOperator.selector);
        refill.pull(USER, 1 * USD);
    }

    function test_limitsHoldEvenForTheOperator() public {
        vm.startPrank(OPERATOR);
        vm.expectRevert(MycelAutoRefill.OverPerPull.selector);
        refill.pull(USER, 21 * USD);

        refill.pull(USER, 20 * USD);
        vm.expectRevert(MycelAutoRefill.TooSoon.selector);
        refill.pull(USER, 20 * USD);

        vm.warp(block.timestamp + 1 days);
        refill.pull(USER, 20 * USD);
        vm.warp(block.timestamp + 1 days);
        // 40 $ déjà pris ce mois-ci : 20 $ de plus dépasseraient 50 $.
        vm.expectRevert(MycelAutoRefill.OverPeriodCap.selector);
        refill.pull(USER, 20 * USD);
        assertEq(refill.available(USER), 10 * USD);
        refill.pull(USER, 10 * USD);

        // Nouvelle période : le plafond repart.
        vm.warp(block.timestamp + 30 days);
        assertEq(refill.available(USER), 20 * USD);
        refill.pull(USER, 20 * USD);
        vm.stopPrank();
        assertEq(usdc.balanceOf(USER), 1000 * USD - 70 * USD);
    }

    function test_userCanStopAtAnyTime() public {
        vm.prank(USER);
        refill.revoke();
        vm.prank(OPERATOR);
        vm.expectRevert(MycelAutoRefill.NoRule.selector);
        refill.pull(USER, 1 * USD);
        assertEq(refill.available(USER), 0);
    }

    function test_withdrawingTheAllowanceAlsoStopsIt() public {
        vm.prank(USER);
        usdc.approve(address(refill), 0);
        vm.prank(OPERATOR);
        vm.expectRevert();
        refill.pull(USER, 1 * USD);
    }

    function test_lowerLimitsDoNotReopenCredit() public {
        vm.prank(OPERATOR);
        refill.pull(USER, 20 * USD);
        // L'utilisateur baisse son plafond à 25 $ : il ne reste que 5 $ ce mois-ci.
        vm.prank(USER);
        refill.setRule(address(usdc), uint128(20 * USD), uint128(25 * USD), 30 days, 1 days);
        vm.warp(block.timestamp + 1 days);
        assertEq(refill.available(USER), 5 * USD);
        vm.prank(OPERATOR);
        vm.expectRevert(MycelAutoRefill.OverPeriodCap.selector);
        refill.pull(USER, 6 * USD);
    }

    function test_capLoweredBelowWhatWasTakenMeansNothingLeft() public {
        vm.prank(OPERATOR);
        refill.pull(USER, 20 * USD);
        vm.prank(USER);
        refill.setRule(address(usdc), uint128(10 * USD), uint128(15 * USD), 30 days, 1 days);
        vm.warp(block.timestamp + 1 days);
        assertEq(refill.available(USER), 0);
        vm.prank(OPERATOR);
        vm.expectRevert(MycelAutoRefill.OverPeriodCap.selector);
        refill.pull(USER, 1 * USD);
    }

    function test_nonsensicalRulesAreRefused() public {
        vm.startPrank(USER);
        vm.expectRevert(MycelAutoRefill.BadRule.selector);
        refill.setRule(address(0), 1, 1, 30 days, 1 days);
        vm.expectRevert(MycelAutoRefill.BadRule.selector);
        refill.setRule(address(usdc), 10, 5, 30 days, 1 days); // plafond < montant
        vm.expectRevert(MycelAutoRefill.BadRule.selector);
        refill.setRule(address(usdc), 10, 10, 1 hours, 1 days); // période trop courte
        vm.expectRevert(MycelAutoRefill.BadRule.selector);
        refill.setRule(address(usdc), 10, 10, 30 days, 1 minutes); // trop fréquent
        vm.stopPrank();
    }

    function testFuzz_neverMoreThanTheCapPerPeriod(uint96[8] calldata amounts, uint32[8] calldata gaps) public {
        uint256 took;
        uint256 start = block.timestamp;
        for (uint256 i; i < 8; ++i) {
            vm.warp(block.timestamp + uint256(gaps[i] % 3 days));
            uint256 a = uint256(amounts[i]) % (25 * USD) + 1;
            vm.prank(OPERATOR);
            try refill.pull(USER, a) {
                took += a;
            } catch {}
        }
        // Sur 8 tentatives étalées sur moins de 30 jours, jamais plus de 50 $.
        if (block.timestamp < start + 30 days) assertLe(took, 50 * USD);
    }
}
