# Port log

Pages ported, in order. One entry per page: files, tools used, what was not done.

## Done before the night run
- Portfolio, Pools list, pool page, Add liquidity (with bring funds from another chain), Swap, Bridge, Mine, sign page.

## Night run
- Add liquidity page cleanup (done, pushed): earnings per day, month and year, min and max distance from price, strip band and mark positions, deposit USD values and the stepper moves now come from `/pools/lp/plan` (`view` field); the script only displays them. `/swap/tokens` takes `otherThan` and `minUsd` so the bring funds list is filtered and sorted by the server.
- Page 1, LP management (done, pushed): `src/web/lp_manage.rs`. Page `/lp/{chain}/{id}?dex=`, fragment `/lp/data`, steps `/lp/build?action=collect|remove|close|claim|unstake&pct=`. Tools used: `wallet_positions` (position, fees, gauge), `build_tx` (every step dry run, sign link), chain reads for the position's liquidity and a dry run of the removal. Percentages, minimum amounts (99 percent of the dry run), dollar amounts per button and the deadline are computed in Rust. Portfolio cards got a Manage button. Works for Uniswap V3 style and Slipstream position managers; a position held by a BTB smart wallet, a Ramses, Algebra or V4 position, and a position staked in a Giga farm show no buttons. Collect and removal come out as the wrapped token, not native ETH. Rebalance is Remove all, then the Add liquidity again link to the pool list (no one tap rebalance). Tested against the live chain for collect and close sign plans (a closed position); removal of a funded position was only unit tested.
- Note: the branch `rust-port-night` is checked out in the main checkout, so this run works on local branch `rpn-work` and pushes `HEAD:rust-port-night`.

## Questions for the owner

## Blocked on Postgres (stored user data)
- Check-ins, alerts, auto-rebalance settings, sessions, quests, profiles.
