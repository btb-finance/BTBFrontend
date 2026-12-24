about: what a wallet holds: tokens, DeFi positions, profit, activity, approvals
when: wallet, my wallet, portfolio, balance, holdings, my tokens, my positions, positions, net worth, pnl, profit, activity, transactions, approval, approvals, allowance, revoke, 0x
use: wallet.overview wallet.tokens wallet.portfolio wallet.positions wallet.position wallet.activity wallet.pnl wallet.approvals contract.resolve_name
---
1. "What is in this wallet": wallet overview. One token: wallet tokens with search. Loans, vaults, staking: wallet portfolio. LP positions: wallet positions (its argument is called address).
2. What happened lately: wallet activity. Risky permissions: wallet approvals.
3. A name such as vitalik.eth works in place of the address.
CALL wallet {"action":"overview","args":{"wallet":"0xWALLET"}}
CALL wallet {"action":"tokens","args":{"wallet":"0xWALLET","search":"USDC"}}
CALL wallet {"action":"portfolio","args":{"wallet":"0xWALLET"}}
CALL wallet {"action":"positions","args":{"address":"0xWALLET"}}
CALL wallet {"action":"approvals","args":{"wallet":"0xWALLET","chain":"all"}}
A full read is kept for up to an hour: if dataAge says it is old, say from when it is. If something could not be read, say which part is missing; never report it as zero.
Good answer: total in dollars, the biggest three to five items with chain and value, then one thing worth doing (idle money, a position out of range, a risky approval).
