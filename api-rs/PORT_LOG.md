# Port log

Pages ported, in order. One entry per page: files, tools used, what was not done.

## Done before the night run
- Portfolio, Pools list, pool page, Add liquidity (with bring funds from another chain), Swap, Bridge, Mine, sign page.

## Night run
- Add liquidity page cleanup (done, pushed): earnings per day, month and year, min and max distance from price, strip band and mark positions, deposit USD values and the stepper moves now come from `/pools/lp/plan` (`view` field); the script only displays them. `/swap/tokens` takes `otherThan` and `minUsd` so the bring funds list is filtered and sorted by the server.
- Page 1, LP management (done, pushed): `src/web/lp_manage.rs`. Page `/lp/{chain}/{id}?dex=`, fragment `/lp/data`, steps `/lp/build?action=collect|remove|close|claim|unstake&pct=`. Tools used: `wallet_positions` (position, fees, gauge), `build_tx` (every step dry run, sign link), chain reads for the position's liquidity and a dry run of the removal. Percentages, minimum amounts (99 percent of the dry run), dollar amounts per button and the deadline are computed in Rust. Portfolio cards got a Manage button. Works for Uniswap V3 style and Slipstream position managers; a position held by a BTB smart wallet, a Ramses, Algebra or V4 position, and a position staked in a Giga farm show no buttons. Collect and removal come out as the wrapped token, not native ETH. Rebalance is Remove all, then the Add liquidity again link to the pool list (no one tap rebalance). Tested against the live chain for collect and close sign plans (a closed position); removal of a funded position was only unit tested.
- Page 2a, Stake as Earn (done, pushed): `src/web/earn_page.rs`. `/earn` (also `/stake`), `/earn/data`, `/earn/build`. Tools: `compare_yield` (lending, vaults, savings, pools; lending and vaults first, 5 pools at most), `staking_rates` (Staking chip, Get buttons link to Swap), `build_lend` (Aave V3, Aave V4 on Ethereum and Avalanche), `build_vault_deposit` (any row with a vault address). Added to the menu and the More sheet. Not done: the old Stake tab was an AI chat agent with Convex sessions and BTB credit (blocked on Postgres, listed below); markets without a one tap builder (Fluid, Compound, Euler, Spark, Kamino) show the rate only. Note: in my local run build_lend answered that Aave V3 is not in the registry on Base; that is existing builder behaviour, not this page.
- Page 2b, Allocate (done, pushed): `src/web/allocate_page.rs`. `/allocate` and `/allocate/data`. Tool: `aero_allocate` (amount typed, or the connected wallet's own sAERO; chain chips; steady only). Ranking, best split, APR and dollars per day are all from the tool. Not done: the allocate transaction itself (no builder tool exists; the button opens app.aero.xyz). Needs an owner decision if a `build_aero_allocate` tool should be written.
- Page 2c, Scan (done, pushed): `src/web/scan_page.rs`. `/scan?chain=&token=`, `/scan/data`. Tools: `find_token` (a name becomes an address), `quick_token_check` (free basic check), `token_safety` (newest full scan if one ran in the last 24 hours). Not done: running a new paid full scan and its BTB credit (stored data, blocked on Postgres); the old screen's token detail panels (holders list, flows, liquidity locks beyond the lpLockedPct field).
- Still to do in this order: Smart LPs (data is in a Convex table filled by a daily Convex job, so it needs that job ported first), Simulate, OPOS pairs (shown as BTB pairs), NFT, Home.
- Note: the branch `rust-port-night` is checked out in the main checkout, so this run works on local branch `rpn-work` and pushes `HEAD:rust-port-night`.

## Questions for the owner

## Blocked on Postgres (stored user data)
- Paid full token scans (credit, stored scan results), Stake tab as the old app had it (AI agent chat, free messages, BTB credit), Check-ins, alerts, auto-rebalance settings, sessions, quests, profiles.
