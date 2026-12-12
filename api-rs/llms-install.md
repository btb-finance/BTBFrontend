# Installing the BTB Finance MCP server

BTB Finance is a hosted remote MCP server. There is nothing to clone, build or install, and no API key is needed.

## Steps

1. Add this entry to the MCP settings file (for Cline: `cline_mcp_settings.json`):

```json
{
  "mcpServers": {
    "btb-finance": {
      "type": "streamableHttp",
      "url": "https://mcp.btb.finance/",
      "disabled": false,
      "autoApprove": []
    }
  }
}
```

2. If the client only supports stdio servers, use this entry instead (needs Node.js 18+):

```json
{
  "mcpServers": {
    "btb-finance": {
      "command": "npx",
      "args": ["-y", "mcp-remote", "https://mcp.btb.finance/"],
      "disabled": false,
      "autoApprove": []
    }
  }
}
```

3. Check it works by calling the `top_pools` tool with `{"chain": "base"}`. It should return a list of pools.

## Notes

- Optional: a free key from https://mcp.btb.finance/account raises the rate limit from 20 to 120 requests a minute. Send it as the `x-api-key` header.
- Tools that build transactions return a sign link for the user to open. The server never signs and never asks for private keys.
- Docs: https://mcp.btb.finance/developers
