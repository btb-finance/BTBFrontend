about: find, rank and compare liquidity pools
when: pool, pools, liquidity, lp, apr, tvl, fee tier, compare pools, best pool, uniswap, aerodrome, aero, pancake, curve, orca, raydium, meteora, dex
use: pool.where pool.top pool.search pool.best_for pool.details pool.compare pool.price pool.dex_summary
---
1. Two tokens and no chain ("I have ETH and USDC, where should I put it?"): pool where, once. It has every chain. Say its answer.words, then best, biggest and mostFees with bestRealAprPct, tvlUsd and fees24hUsd. If best is null, say there is no honest pick yet.
CALL pool {"action":"where","args":{"tokens":"ETH,USDC","amountUsd":1000}}
   Otherwise, one token or pair named: pool search. No token named, or filters such as a chain, a risk grade or stable only: pool top. An amount to invest: pool best_for.
2. To compare, take the "key" of two to five pools from that result and call pool compare once.
CALL pool {"action":"search","args":{"query":"WETH USDC","chain":"base","limit":5}}
CALL pool {"action":"top","args":{"chain":"base","maxRisk":"A","query":"USDC","minTvlUsd":1000000,"sortBy":"tvl","limit":5}}
CALL pool {"action":"best_for","args":{"amountUsd":5000,"chain":"base","maxRisk":"B","limit":3}}
CALL pool {"action":"compare","args":{"pools":["base:0xKEY1","base:0xKEY2"]}}
How to read it: risk goes from A (best) to E (worst). aprPct is for a narrow range that is kept in range; baseAprPct is the plain fee rate for the whole pool. vsHoldPct says if LPs beat simply holding the two tokens: below zero means they lost against holding. measuredDays is how much history is behind it.
Judge a pool by risk, TVL, 24h volume and vsHoldPct together, never by APR alone. When aprConfidence is "low", repeat the warning in aprNote. For "low risk", "safe" or "best" send maxRisk "A", minTvlUsd 1000000 and sortBy "tvl"; use "B" only if A gives fewer than three. Sort by "apr" only when asked for the highest APR.
Write "against just holding" for vsHoldPct and "APR in a narrow range" for aprPct.
Good answer: name the winner and why in one sentence, then one line per pool with TVL, APR, risk and vsHoldPct.
