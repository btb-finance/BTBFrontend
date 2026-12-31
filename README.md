# BTB Finance

[![mcptry](https://mcptry.com/badge/io.github.btb-finance/defi)](https://mcptry.com/servers/io.github.btb-finance/defi)

The web app for [BTB Finance](https://btb.finance): one place for the whole liquidity provider loop. Find a pool, simulate a range, add the position, claim, stake, rebalance and remove it, and get paid every Friday for using the app.

The site, the public API and the MCP server are one Rust program in `api-rs/`, with Postgres for stored data.

## What the app does

| Tab | What it does |
|---|---|
| Home | Daily check-in, XP streak and the weekly BTB payout. |
| Discover | Pools ranked by APR, TVL and 24h volume across supported chains, with your own holdings first. New DEXes appear automatically from the DexScreener and GeckoTerminal registries. |
| Simulate | Fee, impermanent loss and range analysis for any pair on any supported chain, with a 30-day backtest and liquidity depth. Cross-chain research compares one pair across chains. |
| Portfolio | Every token and LP position you hold. Claim, stake, unstake, remove and rebalance from the same card. Several wallets can be linked into one profile. |
| Smart LPs | The LPs who stayed in range and beat holding on the pools we track. Copy any range in one tap. |
| Swap | Best price across DEXes on 18 chains through KyberSwap, plus bridging through LI.FI. |
| Agent | AI assistant that reads your portfolio, answers LP questions and flags risks. |
| Allocate | Which Aero pools pay your sAERO the most per day, the best split, and allocation in one step. |
| Token Scan | Grade any token on safety, liquidity, holders and flow, and get the LP range it calls for (`/scan`). |

Full LP management (add, manage, rebalance, stake) covers:

| Chain | DEXes |
|---|---|
| Ethereum | Uniswap V3, Uniswap V4, PancakeSwap V3, SushiSwap V3, Metric |
| Base | Uniswap V3, Uniswap V4, PancakeSwap V3, Aero and Aerodrome Slipstream with gauge staking |
| BNB Chain | Uniswap V3, Uniswap V4, PancakeSwap V3, Metric |
| Robinhood Chain | Uniswap V3, Uniswap V4, PancakeSwap V3, SushiSwap V3, Aero, Giga V3 with MasterChef staking, Ramses V3, UP with gauge staking, Alandale, Metric |
| Arc | Uniswap V3, Uniswap V4, Aerodrome Slipstream |

Other chains are covered by Discover and Simulate only.

The LP tools are free. BTB takes a 1% fee on swaps routed through the app and shares that revenue with users every Friday in proportion to the XP they earned that week. The in-app manual at `/docs` describes every flow.

## Running locally

```bash
cd api-rs
PORT=8080 cargo run
```

Open http://localhost:8080. It starts without any secrets; see [api-rs/README.md](./api-rs/README.md) for the settings.

```bash
cargo test                          # from api-rs
node scripts/registry.mjs check     # check the protocol registry
```

## Project layout

```
api-rs/      The site, the API and the MCP server (Rust)
registry/    One file per protocol: contracts, chains and links. Built into api-rs/data/registry.json
plugins/     The BTB plugin for Claude Code
convex/      The earlier backend, being retired, with the files it still uses in src/
```

## Contributing

Developers, designers and testers are welcome. Contributors earn BTB rewards and weekly recognition based on the impact of their work. [CONTRIBUTING.md](./CONTRIBUTING.md) covers setup and the project structure.

## Links

- App: https://btb.finance
- Docs: https://btb.finance/docs
- X: https://x.com/BTB_Finance
- Discord: https://discord.gg/bqFEPA56Tc

## BTB for Claude

- **Connector** (claude.ai, Claude Code, any MCP client): `https://btb.finance/api/mcp`. Read-only: pools, risk grades, LP plans, earnings estimates, every LP position a wallet holds, auto-management status, and links the user signs on btb.finance. Code: `api-rs/src`.
- **Claude Code plugin** (connector, skills and the `lp-manager` agent): `/plugin install btb-finance --marketplace btb-finance/BTBFrontend`. Code: `plugins/btb-finance`.
