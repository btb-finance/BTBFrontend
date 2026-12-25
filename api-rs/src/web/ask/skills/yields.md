about: compare what a token can earn: lending, vaults, staking, fixed rates, rewards
when: yield, yields, apy, earn, interest, staking, stake, lst, pendle, fixed rate, fixed yield, merkl, rewards, incentive, vault, vaults, supply rate, lend, lending, aave, morpho, compound, best place for my, idle, last year, history of rates
use: yield.compare yield.vaults yield.staking yield.pendle yield.merkl lend.rates
---
1. "Where do I earn most on X": yield compare with that token. For low risk add stableOnly true and minTvlUsd 10000000.
2. Two protocols against each other: yield compare with the token and one protocol, once for each protocol, both calls together. lend rates also shows what borrowing costs.
3. Staking ETH, SOL or HYPE: yield staking. A rate locked until a date: yield pendle. Sponsored rewards: yield merkl.
Vaults of any project, or only those that give the money back at once: yield vaults. It leaves out vaults of unknown makers; never recommend one that says unverified.
CALL yield {"action":"compare","args":{"token":"USDC","minTvlUsd":10000000,"limit":6}}
CALL yield {"action":"vaults","args":{"chain":"base","token":"USDC","instantOnly":true,"limit":6}}
CALL yield {"action":"compare","args":{"token":"USDC","protocol":"aave","minTvlUsd":10000000,"limit":5}}
CALL yield {"action":"compare","args":{"token":"USDC","protocol":"morpho","minTvlUsd":10000000,"limit":5}}
CALL lend {"action":"rates","args":{"token":"USDC","chain":"base","limit":5}}
CALL yield {"action":"staking","args":{"token":"SOL"}}
CALL yield {"action":"pendle","args":{"limit":6}}
CALL yield {"action":"merkl","args":{"chain":"base","limit":6}}
How to read it: baseApyPct is paid in the token itself, rewardApyPct in other tokens and can stop. apy30dPct or avg30dApyPct is the 30 day average: when the rate now is far above it, say it is a spike. steady true means the rate has held. Pendle rates count only if held to maturity. A Morpho vault has its own name (such as "Re7 USDC") but takes the plain token.
Time: we have the rate now and the 30 day average, not a full year of history. If asked about a year or years, say so and compare the 30 day averages.
Money estimate: use the tool's own numbers; one simple step such as "about 5% a year" is fine.
Good answer: best steady choice, best high choice with its risk, one line each with rate now, 30 day average and TVL.
