about: the wider market: gas, protocol sizes, chains, stablecoin flows, mood, hacks, predictions
when: gas, gwei, fees on ethereum, tvl of, biggest protocol, chain, chains, stablecoin supply, inflow, outflow, sentiment, fear, greed, mood, hack, hacked, exploit, prediction, polymarket, odds, market today, order book, quickx, bid, ask, spread
use: market.now market.gas market.protocol_tvl market.chain_summary market.stablecoin_flows market.sentiment market.hacks market.prediction_markets market.list_protocols market.get_protocol market.order_books
---
Each question is usually one call. Without a chain, market gas gives every chain at once.
What is going on, or anything to worry about: market now, one call, worst first. Say what it could not read (notChecked).
CALL market {"action":"now","args":{}}
CALL market {"action":"gas","args":{}}
CALL market {"action":"protocol_tvl","args":{"query":"aave","limit":5}}
CALL market {"action":"chain_summary","args":{"chain":"base"}}
CALL market {"action":"stablecoin_flows","args":{"limit":10}}
CALL market {"action":"sentiment","args":{}}
CALL market {"action":"hacks","args":{"limit":5}}
CALL market {"action":"prediction_markets","args":{"query":"bitcoin","limit":5}}
CALL market {"action":"order_books","args":{}}
Order books: QuickX spot markets on Base, read only. Null is not known, not zero.
Gas: give the dollar cost of a transfer and a swap from estCostUsd, not only gwei. Hacks: name, date, amount and how it happened.
Good answer: the number asked for first, then two or three lines that give it meaning.
