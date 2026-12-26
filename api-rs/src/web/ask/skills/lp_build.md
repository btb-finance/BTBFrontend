about: open, change or close an LP position, and automatic range management
when: move to a new range, compound, reinvest, exit everything, put, into, provide liquidity, invest in the pool, add liquidity, open position, zap, remove liquidity, close position, close my, collect fees, unstake, rebalance, auto manage, automatic, manage my position
use: wallet.positions wallet.position build.zap build.bridge_and_zap build.manage_position build.auto_manage build.bundle build.add_liquidity_link manage.auto_manage_status manage.auto_manage_setup
---
1. A new deposit with one token: build zap with the pool key. If they want to pick the range by hand, give the Add liquidity button of the pool instead.
2. Collect, remove, close, stake or unstake: wallet positions for the tokenId and chain, then build manage_position. Its own action goes INSIDE args.
3. More than one thing at once is one build bundle, signed once. Its recipes: rebalance (close, swap what is needed, open a new range, stake again), exit (close, sell all into one token, optional to), compound, zap_and_stake.
4. Automatic range management: manage auto_manage_status shows it. build auto_manage (start, take_out, top_up) makes the steps; after signing, the owner finishes at its page, /portfolio/auto.
CALL build {"action":"zap","args":{"pool":"base:0xKEY","token":"ETH","amount":"0.05","rangePct":10}}
CALL wallet {"action":"positions","args":{"address":"0xWALLET"}}
CALL build {"action":"manage_position","args":{"chain":"base","tokenId":"123","action":"collect"}}
CALL build {"action":"manage_position","args":{"chain":"base","tokenId":"123","action":"remove","percent":50}}
CALL build {"action":"bundle","args":{"chain":"base","recipe":"rebalance","tokenId":"123","rangePct":5}}
CALL build {"action":"bundle","args":{"chain":"base","recipe":"increase","tokenId":"123","token":"USDC","amount":"50"}}
CALL build {"action":"bundle","args":{"chain":"base","recipe":"exit","tokenId":"123","tokenOut":"USDC"}}
CALL manage {"action":"auto_manage_status","args":{"address":"0xWALLET"}}
Removing pays out both tokens. Say the range and whether it is in range now.
Good answer: which position, what comes back or goes in, unclaimed fees, the dry run result.
