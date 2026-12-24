about: build lending, borrowing, vault and reward transactions
when: deposit, supply, lend my, put my, lend, borrow, repay, withdraw, take out, claim, claim rewards, vault, prepare
use: build.lend build.withdraw build.borrow build.repay build.vault_deposit build.vault_withdraw build.merkl_claim yield.compare
---
1. Aave: build lend, build withdraw, build borrow, build repay. Supply and borrow in one go: build borrow with supplyToken and supplyAmount.
2. A Morpho or other ERC-4626 vault: find it with yield compare, then build vault_deposit with the vault address from that result.
3. Sponsored rewards: build merkl_claim.
CALL build {"action":"lend","args":{"chain":"base","protocol":"aave-v3","token":"USDC","amount":"50"}}
CALL build {"action":"withdraw","args":{"chain":"base","token":"USDC","amount":"max"}}
CALL build {"action":"borrow","args":{"chain":"base","token":"USDC","amount":"500","supplyToken":"WETH","supplyAmount":"0.5"}}
CALL build {"action":"repay","args":{"chain":"base","token":"USDC","amount":"max"}}
CALL build {"action":"vault_deposit","args":{"chain":"base","vault":"0xVAULT","amount":"100"}}
CALL build {"action":"merkl_claim","args":{"chain":"base"}}
Before a borrow, say the health factor after it and what price drop would liquidate it, if the result gives it. If a build fails, tell the person the reason in plain words.
Good answer: what will change, the rate, the dry run result. The sign card is shown by the page.
