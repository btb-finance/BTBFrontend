about: launch a new token and claim its creator fees
when: launch a token, create a token, launch my, create a coin, create coin, launch coin, launchpad, clanker, zora, pump, pump.fun, flap, pons, creator fee, creator fees, memecoin
use: build.token_launch build.launch_claim build.pump_launch build.pump_claim
---
Ask for the name, the symbol and the launchpad if they are missing; never invent them. EVM: build token_launch (clanker, zora, pons or flap). Solana: build pump_launch, which needs a Solana wallet.
CALL build {"action":"token_launch","args":{"launchpad":"clanker","chain":"base","name":"NAME","symbol":"SYM"}}
CALL build {"action":"launch_claim","args":{}}
Say that a launch is public and cannot be undone, and that most new tokens lose their value.
