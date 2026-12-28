about: funding rates and perpetual markets: who pays, where to go long or short
when: funding, funding rate, perp, perps, perpetual, futures, long, short, open interest, hyperliquid, dydx, basis, carry, delta neutral, paid to long, paid to short
use: perps.funding_rates perps.funding_arb perps.funding_basis perps.funding_calc perps.funding_past perps.markets perps.positions perps.history
---
Rule: a positive funding rate means longs pay shorts. A negative rate means shorts pay longs.
1. Rate of a coin: perps funding_rates with symbol, once per coin.
2. "Where do I go long and where short": perps funding_arb. Go LONG on longVenue (lowest rate) and SHORT on shortVenue (highest rate), the same size on both. You earn the difference and the price moves cancel out.
3. Real cost for a trade size: perps funding_basis.
4. "What would I make with $2,000": perps funding_calc with the two venues and amountUsd. Past payments of a pair: perps funding_past.
5. Hyperliquid prices and open interest: perps markets. Someone's trades: perps positions.
CALL perps {"action":"funding_rates","args":{"symbol":"BTC","limit":15}}
CALL perps {"action":"funding_arb","args":{"mode":"perp_vs_perp","minAprPct":10,"minOpenInterestUsd":5000000,"maxPriceGapPct":1,"steadyOnly":true,"limit":8}}
CALL perps {"action":"funding_arb","args":{"mode":"spot_vs_perp","minAprPct":10,"minOpenInterestUsd":5000000,"maxPriceGapPct":1,"limit":8}}
CALL perps {"action":"funding_basis","args":{"tradeSizeUsd":10000,"minAprPct":10,"minOpenInterestUsd":5000000,"maxPriceGapPct":1,"limit":8}}
CALL perps {"action":"funding_calc","args":{"symbol":"BTC","longVenue":"Gate","shortVenue":"Hyperliquid","amountUsd":2000,"leverage":2,"days":30}}
CALL perps {"action":"funding_past","args":{"symbol":"BTC","longVenue":"Gate","shortVenue":"Hyperliquid","days":30}}
Choosing: always send those limits, they remove thin markets and coins in trouble. If nothing comes back, ask once more without steadyOnly and say the rate is new. Even then a spread above 200 is usually a short spike: prefer a lower one on a large coin and say why.
How to read it: earned (last24h, last7d, last30d) is what the pair really paid, lead with afterFeesPct from it; null means not known, never zero. Always repeat the warnings. spreadAprPct is a yearly pace before fees, breakEvenDays is how long until fees are earned back, estRoundTripFeesPct is the cost to open and close both sides.
Good answer: coin, LONG on this venue, SHORT on that venue, spread a year, days to earn back the fees, open interest, then the main risk: rates flip and each side can be liquidated alone. BTB does not place perp orders: give the trade links from the result.
