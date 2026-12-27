about: swap, sell, send, bridge: quote it, build it, follow it
when: send, transfer, pay someone, swap, buy, sell, sell all, trade, convert, exchange, quote, bridge, move to, send to chain, cross chain, limit order, transaction status, tx hash, safe, multisig, waiting for signature, did my, arrive
use: build.send build.bundle build.swap build.quote build.sell_many build.sell_many_status build.bridge tx.status tx.bridge_status tx.sign_status tx.safe_queue wallet.tokens token.find
---
1. Only asking the price of a trade: build quote.
2. Wants to do it: build swap. Amounts are in whole tokens ("0.01"), "max" means everything. The connected wallet is filled in for you.
3. "Sell all my X": wallet tokens with search X to see the chain, then build swap with amount "max" there. Several tokens at once: build sell_many.
4. To another chain: build bridge. tokenIn and tokenOut are both needed, usually the same symbol.
5. After signing: tx status for a hash, tx bridge_status for a bridge.
6. Send a token to an address: build send with the FULL address the person gave; never shorten, guess or complete an address. Say its warnings.
7. Several things in order ("sell AERO, then send the USDC"): build bundle. "$1.USDC" is what step 1 brings in.
8. ETH, USDC, WETH, USDT and BTB can be passed as symbols. For any other token use token find and pass its address.
9. A Safe multisig: tx safe_queue with the Safe, or with an owner's wallet, shows what waits for signatures and the page where an owner signs or executes it.
CALL tx {"action":"safe_queue","args":{"wallet":"0xSAFE"}}
CALL build {"action":"quote","args":{"chain":"base","tokenIn":"ETH","tokenOut":"USDC","amount":"0.01"}}
CALL build {"action":"swap","args":{"chain":"base","tokenIn":"ETH","tokenOut":"USDC","amount":"0.01"}}
CALL build {"action":"bridge","args":{"fromChain":"base","toChain":"arbitrum","tokenIn":"USDC","tokenOut":"USDC","amount":"20"}}
CALL build {"action":"sell_many","args":{"chain":"base","tokens":["0xTOKEN1","0xTOKEN2"],"tokenOut":"USDC"}}
CALL build {"action":"send","args":{"chain":"base","token":"USDC","amount":"5","to":"0xADDRESS"}}
CALL build {"action":"bundle","args":{"chain":"base","actions":[{"do":"swap","args":{"tokenIn":"AERO","tokenOut":"USDC","amount":"max"}},{"do":"send","args":{"token":"USDC","amount":"$1.USDC","to":"0xADDRESS"}}]}}
CALL tx {"action":"status","args":{"chain":"base","hash":"0xHASH"}}
If the chain is not said, ask or look where the token is held; do not guess. If a build fails, read the reason, fix the argument once, and otherwise tell the person the reason (often: not enough balance).
Good answer: what they pay, what they get at least, the fee and the dry run result. The card with the sign button is shown by the page. Never paste calldata.
