about: borrow against a token, loan health, leverage loops, liquidations
when: borrow, borrowing, loan, collateral, ltv, health factor, liquidation, liquidated, loop, looping, leverage, debt, repay
use: lend.borrow_options lend.loan_health lend.crash_test lend.loop_preview lend.liquidations_upcoming yield.staking
---
1. "Borrow X against Y": lend borrow_options. ETH and BTC also cover their wrapped forms. Leave out borrow for any dollar stablecoin.
2. "Is my loan safe": lend loan_health with the wallet and the chain, or only the wallet for all main chains. It covers Aave V3, SparkLend, Morpho and Compound V3. When the person gives the numbers, still call it, with collateralUsd, debtUsd and liquidationThresholdPct in place of the wallet; it works out the price drop.
3. A loop (stake, borrow, stake again) pays only if what the collateral earns is above the borrow rate: lend loop_preview works it out with all fees, the liquidation price and the days to earn the fees back. Staked ETH: wstETH against WETH. Short ETH: USDC against WETH; say that it loses money when ETH rises. Repeat its headline and warnings, and never call it safe income.
4. "What if ETH drops 30%", "at what price am I liquidated": lend crash_test with the wallet, coin and drops. Say what notCovered lists. It is a result, never advice.
CALL lend {"action":"borrow_options","args":{"collateral":"WETH","borrow":"USDC","chain":"base","limit":5}}
CALL lend {"action":"loan_health","args":{"wallet":"0xWALLET","chain":"base"}}
CALL lend {"action":"loop_preview","args":{"chain":"base","collateral":"wstETH","debt":"WETH","amount":"1","rounds":2,"ltvPct":50}}
CALL lend {"action":"crash_test","args":{"wallet":"0xWALLET","coin":"ETH","drops":[10,30,50]}}
CALL lend {"action":"loan_health","args":{"collateralUsd":3000,"debtUsd":1200,"liquidationThresholdPct":83,"maxLtvPct":80}}
How to read it: borrowApyPct is the yearly cost, maxLtvPct the most you can borrow, availableToBorrowUsd what is left. Health factor below 1 means liquidation. Never suggest borrowing at the maximum: half of maxLtvPct is a calm level. Variable rates move.
Good answer: cheapest market, its yearly cost, how much they could borrow safely, and the price drop that would cause liquidation when a tool gives it.
