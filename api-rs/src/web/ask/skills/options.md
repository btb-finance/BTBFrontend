about: option prices: covered calls and cash secured puts, and a wallet's options
when: option, options, covered call, covered calls, cash secured put, put, puts, calls, premium, strike, greek, bebop options, expiry, sell a call, sell a put
use: yield.options wallet.options build.option
---
1. "What can I earn selling calls on ETH": yield options with the coin and type. Add maxDays and maxChancePct when the person wants short or careful ones.
2. "My options": wallet options with the wallet.
3. BTB does not sell options: say so when asked. One that ended on Base can be redeemed: build option with the wallet, the optionToken and action redeem.
CALL yield {"action":"options","args":{"underlying":"ETH","type":"call","maxDays":30,"limit":6}}
CALL wallet {"action":"options","args":{"wallet":"0xWALLET"}}
CALL build {"action":"option","args":{"wallet":"0xWALLET","option":"0xOPTION","action":"redeem"}}
How to read it: indicative prices are not offers; say so. The yearly rate is one premium scaled to a year and leaves out losses. Always say what the seller gives up (sellerGivesUp), and repeat restricted when it is there. The venue does not serve every country.
Good answer: strike, end date, premium, yearly rate, chance of exercise, and what is given up.
