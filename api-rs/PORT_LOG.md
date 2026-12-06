# Port log

Pages ported, in order. One entry per page: files, tools used, what was not done.

## Done before the night run
- Portfolio, Pools list, pool page, Add liquidity (with bring funds from another chain), Swap, Bridge, Mine, sign page.

## Night run
- Add liquidity page cleanup (done, pushed): earnings per day, month and year, min and max distance from price, strip band and mark positions, deposit USD values and the stepper moves now come from `/pools/lp/plan` (`view` field); the script only displays them. `/swap/tokens` takes `otherThan` and `minUsd` so the bring funds list is filtered and sorted by the server.
- Page 1, LP management (in progress): plan is `src/web/lp_manage.rs` with `/lp/{chain}/{id}` page, `/lp/data` fragment and `/lp/build` (collect, remove 25/50/75/100 percent, close, unstake, claim) built with `build_tx` and signed through `window.btbRun`. Uniswap V3 style and Slipstream only. Next: write it, link a Manage button from Portfolio cards.
- Note: the branch `rust-port-night` is checked out in the main checkout, so this run works on local branch `rpn-work` and pushes `HEAD:rust-port-night`.

## Questions for the owner

## Blocked on Postgres (stored user data)
- Check-ins, alerts, auto-rebalance settings, sessions, quests, profiles.
