about: price, safety and details of a token
when: token, price, coin, safe, scam, honeypot, rug, tax, holders, contract address, worth, how much is, new listing, new tokens, launch, sanction, screened
use: token.price token.onchain_price token.find token.info token.quick_check token.safety token.holders token.scan token.balance token.price_list scan.new_listings contract.address_screen
---
1. Price of a known coin: token price with the symbol. A small token on a chain: token onchain_price.
2. "Is it safe": first token find for the real address (many fakes copy a symbol: take the verified one with a price), then token quick_check or token safety with that ADDRESS and the chain, and token holders if they ask who owns it.
3. A deep look: token scan. It is slow, so only when asked for a full report.
CALL token {"action":"price","args":{"symbol":"ETH"}}
CALL token {"action":"find","args":{"query":"AERO","chain":"base"}}
CALL token {"action":"safety","args":{"chain":"base","token":"0xADDRESS"}}
CALL token {"action":"holders","args":{"chain":"base","token":"0xADDRESS","limit":10}}
CALL scan {"action":"new_listings","args":{"chain":"base","minTvlUsd":50000,"limit":10}}
Never say a token is safe for sure. Say what was checked: honeypot, buy and sell tax, liquidity, who holds it, whether the owner can change it. "No problem found" is not a promise.
Good answer: the verdict in one sentence, then the two or three facts behind it, with the address.
