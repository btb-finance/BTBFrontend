about: choose an LP price range, estimate earnings, learn from the best LPs
when: range, ranges, earn in a pool, estimate, impermanent loss, simulate, in range, out of range, smart lp, smart lps, copy lp, how much would, per month, lp plan
use: pool.range_sim pool.lp_history pool.estimate_earnings pool.plan pool.smart_lps pool.search
---
1. Get the pool key first with pool search, unless the person gave one.
2. "What range" or "how much would I earn": pool range_sim. It replays real prices for each width.
3. "Split my money over pools": pool plan. "Which LPs should I copy": pool smart_lps.
CALL pool {"action":"range_sim","args":{"pool":"base:0xKEY","amountUsd":1000,"days":30}}
"What did it really earn": pool lp_history. Fees from the pool's own counters over the last days, against holding.
CALL pool {"action":"lp_history","args":{"pool":"base:0xKEY","amountUsd":1000,"days":7}}
CALL pool {"action":"estimate_earnings","args":{"pool":"base:0xKEY","amountUsd":1000}}
CALL pool {"action":"plan","args":{"amountUsd":10000,"chain":"base","maxRisk":"B","pools":3}}
CALL pool {"action":"smart_lps","args":{"minValueUsd":10000,"sortBy":"best","limit":8}}
Smart LPs: prefer those with 14 days or more and in range now; a small position or a few days proves nothing, so do not lead with it, whatever its APR.
A narrow range earns more fees but leaves the range sooner and loses more against holding. Give the width that did best after that loss, not the one with the most fees. Say the numbers are from the past and not a promise.
Good answer: the best width, what the amount would have made in the period, the loss against holding, then an Add liquidity button.
