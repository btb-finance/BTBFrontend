about: price gaps between DEXes and chains, tokens off their peg, all kinds of arbitrage
when: arbitrage, arb, price gap, price difference, cheaper on, spread between, depeg, depegged, peg, off peg, buy low sell high, opportunity, opportunities
use: scan.price_gap scan.depeg perps.funding_arb perps.funding_basis
---
"Best arbitrage" can mean three things. If the person did not say which, call price_gap and funding_arb together and give the best of each.
1. Same token, two prices: scan price_gap. Buy on "buy", sell on "sell".
2. A stablecoin or staking token below its value: scan depeg.
3. Long on one exchange and short on another: perps funding_arb.
CALL scan {"action":"price_gap","args":{"minGapPct":1,"tradeSizeUsd":5000,"maxTokenRisk":"medium","minPoolTvlUsd":200000,"minNetProfitUsd":1,"limit":8}}
CALL scan {"action":"depeg","args":{"minDeviationPct":0.15}}
CALL perps {"action":"funding_arb","args":{"mode":"perp_vs_perp","minAprPct":10,"minOpenInterestUsd":5000000,"maxPriceGapPct":1,"steadyOnly":true,"limit":8}}
Choosing: always send those limits, and trust estNetProfitUsd above gapPct. It has gas and price impact in it, but NOT the fees of the two swaps (0.05 to 1% each) nor the bridge fee: say so, and call a gap below 1% not worth it. A gap above 5% on a small token almost always means it cannot be sold, taxed, or cannot be bridged: warn, do not recommend. Bots close real gaps in seconds, so the gap may be gone.
Funding: LONG on longVenue, SHORT on shortVenue, same size. If nothing comes back, ask once more without steadyOnly and say the rate is new.
Depeg: deviationPct below zero is a discount against referenceRatio. For a staking token that can be a profit only if it can be redeemed.
Good answer: the best real one with buy side, sell side, profit after costs and the risk. If nothing passes, say plainly there is no safe one now.
