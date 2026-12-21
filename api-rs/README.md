<p align="center"><img src="assets/logo-400.png" width="120" alt="BTB Finance"></p>

# BTB Finance MCP server and DeFi API

[![Indexed on TensorBlock MCP Index](https://mcp-index.tensorblock.co/v1/servers/github-btb-finance-btbfrontend-5fc7a07f/badge.svg)](https://www.tensorblock.co/mcp/servers/github-btb-finance-btbfrontend-5fc7a07f)

A remote MCP server and REST API for DeFi on 50+ EVM chains and Solana. Written in Rust, stateless, no sign up.

- MCP (Streamable HTTP): `https://mcp.btb.finance/`
- REST: `https://mcp.btb.finance/api/v1`
- Docs: https://mcp.btb.finance/developers
- OpenAPI: https://mcp.btb.finance/openapi.json
- Official MCP Registry: `io.github.btb-finance/defi`

## What it does

- **Pools:** wash-filtered liquidity pools with A to E risk grades, best pools for a token, pool details and live prices
- **LP planning:** range simulation, fee estimates, LP plans and auto rebalance setup
- **Wallets:** portfolios, LP positions, P&L, activity, token approvals, Safe audits
- **Yields:** lending, staking, Pendle fixed rates, Merkl incentives, vaults
- **Tokens:** search, price, safety checks, real world assets
- **Transactions:** swaps, bridges (59 chains), lending, LP adds, token launches. Every build is a dry run and comes back as a sign link. The server never signs and holds no keys.

## Connect

No key is needed. Add the server to any MCP client.

**Claude Code**

```bash
claude mcp add --transport http btb-finance https://mcp.btb.finance/
```

**Cursor, Cline, Windsurf, VS Code and other clients** (`mcp.json` or the client's MCP settings):

```json
{
  "mcpServers": {
    "btb-finance": {
      "type": "streamableHttp",
      "url": "https://mcp.btb.finance/"
    }
  }
}
```

Clients that only speak stdio can use a bridge:

```json
{
  "mcpServers": {
    "btb-finance": {
      "command": "npx",
      "args": ["-y", "mcp-remote", "https://mcp.btb.finance/"]
    }
  }
}
```

**REST**

```bash
curl -s 'https://mcp.btb.finance/api/v1/pools?chain=base&sortBy=fees&limit=5'
curl -s https://mcp.btb.finance/api/v1/tools
```

## Pricing

- **Free:** 20 requests a minute without a key, 120 a minute with a free key from https://mcp.btb.finance/account
- **Pay per call:** x402 v2 at `https://mcp.btb.finance/api/x402/{tool}`, USDC on Base, Polygon, Arbitrum or Solana, no account. Prices: https://mcp.btb.finance/api/v1/pricing. Discovery: https://mcp.btb.finance/.well-known/x402.json

## Run it yourself

```bash
cargo run --release
# listens on PORT (default 8080)
```

Or with Docker, using the `Dockerfile` in this folder.

## Contact

hello@btb.finance. Not financial advice.

## License

MIT
