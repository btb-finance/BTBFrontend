# Port the old BTB app to the Rust site

Goal: every page people use on btb.finance is served by this Rust service (api-rs, runs on Flux), so the old Next.js app on
Netlify can be switched off and Netlify stops costing money. Work only in Rust. No new TypeScript.

## Where things are

- `api-rs/src/web.rs`: the site shell (header, tab bar, theme, soft navigation), shared CSS, routes, small pages.
- `api-rs/src/web/portfolio_page.rs`: Portfolio. `swap_page.rs`: Swap, Bridge, the shared wallet signing script `RUN_JS`.
  `pool_lp.rs`: the Add liquidity page. `mine_page.rs`: Mine.
- Every number on a page must come from an API tool (`api()` / `api_uncounted()` call `crate::run_tool`). No logic in the page
  beyond drawing what the tools return. Look at how `pool_lp.rs` (plan and build endpoints plus a small script) is built and copy
  that pattern.
- The old screens to port are in `src/components/screens/*.tsx` and `src/components/*.tsx` (read them for what each page shows
  and which tools they call). The old API routes are in `src/app/api/*`.

## Pages to port, in this order

1. LP management (open positions: remove liquidity, collect fees, rebalance, close). Old: `PortfolioScreen.tsx`,
   `CreatePosition.tsx`, `ManagePosition*`. Reuse `/portfolio` data and the `btbRun` signing script. Only call existing build tools.
2. Smart LPs (`SmartLpsScreen.tsx`), Scan (`ScanScreen.tsx`, tools `quick_token_check`, `token_safety`), Stake (`StakeScreen.tsx`,
   tools `staking_rates`, `compare_yield`, `build_vault_deposit`, `build_lend`), Allocate (`AllocateScreen.tsx`, tool `aero_allocate`).
3. Simulate (`SimulateScreen.tsx`), OPOS pairs (`OposPairsScreen.tsx`), NFT (`NFTScreen.tsx`).
4. Home page of the new site if it is thinner than the old one.

Pages that need stored user data (Check-ins, alerts, auto-rebalance settings, sessions, quests, profiles) read and write
Convex today. Do NOT build those. List them in `PORT_LOG.md` as blocked on Postgres.

## Hard rules

- Work on branch `rust-port-night`. Commit small and often. Never push to `main`. Never merge. Open a DRAFT pull request at the
  end against `main` and describe what was done.
- Do not deploy, do not touch Flux, Cloudflare, Netlify or Convex, do not run `npx convex ...`, do not change any secret or env.
- Never move money. Do not write code that signs or sends transactions from the server. Wallet actions are built as unsigned
  steps and signed in the user's own wallet through `window.btbRun`.
- Do not touch rewards payouts or auto-rebalance code.
- Do not change the public API tool names, arguments or output shapes (other people call them).
- Do not put AI or tool attribution in commits, code or the PR. Commit as `iownducks <rednetworkapp@gmail.com>`.
- No emojis or decorative glyphs. No dashes as punctuation in user facing text. Public copy says BTB, never OPOS (OPOS is only
  the tax mechanism). Contact is by email only. No phone numbers.
- Mobile first: phone width 390px, edge to edge with tiny side margins, no horizontal scrolling, no keyboard auto opening, show
  data not explanations (no descriptive sentences or page titles on data pages), responses in milliseconds (the page shell is
  instant and data fills in).
- Do not install tools on the machine beyond what `cargo` needs.

## Check before every commit

```
cd api-rs && cargo build && cargo test
```

All tests must pass. Add tests for new pure functions. After each page, add a line to `api-rs/PORT_LOG.md`: page, files, tools
used, what was not done.

## Stop

Stop when the pages above are done, when a step needs a decision from the owner (write it in `PORT_LOG.md` under Questions and
move on to the next page), or after 8 hours of work. Leave the branch building and the tests passing.
