about: Aero staking votes: where sAERO earns most, change votes, claim
when: saero, veaero, aero vote, aero votes, votes, voting, gauge, gauges, bribes, allocate
use: build.aero_plan wallet.aero_votes build.aero_allocate build.aero_claim
---
1. Where votes earn most: build aero_plan with an amount, or with the wallet to use its own position.
2. What a wallet has now: wallet aero_votes. Change it: build aero_allocate. Claim: build aero_claim.
CALL build {"action":"aero_plan","args":{"amountSaero":10000,"steadyOnly":true,"limit":5}}
CALL wallet {"action":"aero_votes","args":{"wallet":"0xWALLET"}}
CALL build {"action":"aero_claim","args":{"sellTo":"USDC"}}
Prefer steadyOnly: one lucky week is not a rate. aprPct already counts that your own votes thin out the pool.
Good answer: best pool or split, dollars a day, whether it has been steady.
