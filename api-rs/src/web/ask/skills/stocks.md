about: tokenized stocks and real world assets on chain
when: tokenized, stock, stocks, tesla, tsla, nvidia, nvda, apple, spy, etf, rwa, treasury, t-bill, gold, real world, coinbase stocks, xstocks, ondo
use: stocks.tokenized_stocks stocks.tokens stocks.markets stocks.venues stocks.rwa_tokens token.price
---
1. One company: stocks tokenized_stocks with query (the ticker). Every token of it with issuer and legal limits: stocks tokens.
2. Where it trades and pool yields: stocks markets, or pool search with the token's symbol for its biggest pools.
3. Exchanges ranked: stocks venues. Treasuries, gold and funds: stocks rwa_tokens.
CALL stocks {"action":"tokenized_stocks","args":{"query":"TSLA","limit":3}}
CALL stocks {"action":"tokens","args":{"ticker":"TSLA","limit":10}}
CALL stocks {"action":"markets","args":{"chain":"base","limit":10}}
CALL stocks {"action":"rwa_tokens","args":{"type":"treasury","limit":10}}
A tokenized stock is a token from an issuer, not the share itself, and many issuers do not allow people from some countries. Outside US market hours the token price can drift from the last share price.
Good answer: the biggest market first with chain, venue, liquidity and volume, then the issuer and who may buy it.
