//! `/vs/{slug}` for wallet and portfolio data APIs: Zapper, Dune SIM, OneBalance, Mobula, DeBank, Moralis, GoldRush, Allium,
//! Zerion, Octav, Codex and Bitquery. Each page says what the other one does that BTB does not, in as many words as the reverse. A service that has
//! closed gets a table of what each call becomes here, with "Not here" where nothing does.

use super::seo_pages::{seo_links, STYLE};
use super::*;

pub struct ApiComp {
    pub slug: &'static str,
    pub name: &'static str,
    title: &'static str,
    desc: &'static str,
    /// The line under the link on the hub.
    pub card: &'static str,
    /// The answer in a few sentences, before anything else.
    answer: &'static str,
    /// What to compare: feature, them, BTB.
    rows: &'static [(&'static str, &'static str, &'static str)],
    /// For people moving an app: what they called, what to call here. Empty when there is nothing to map.
    map: &'static [(&'static str, &'static str)],
    /// The same job in code: what it does, their call, our call. Empty when nobody has to move.
    code: &'static [(&'static str, &'static str, &'static str)],
    /// What they have and BTB does not.
    gaps: &'static [&'static str],
    faq: &'static [(&'static str, &'static str)],
    source: &'static str,
    pub checked: &'static str,
}

const DAY: &str = "2026-12-30";
const NONE: &str = "Not here";

const FREE: &str = "Free: 20 calls a minute without a key, 120 with a free key, no monthly cap";
const TOKENS: &str = "About 40 EVM chains and Solana";
const DEFI: &str = "Lending, vaults, staking and locked tokens on about 36 EVM chains and on Solana. LP positions on Ethereum, Base, BNB Chain, Robinhood Chain, Arc, Unichain and Solana";
const ACTIVITY: &str = "Token and coin transfers on 7 EVM chains, up to 365 days back, and recent Solana transactions";
const PNL: &str = "LP positions only: value over time, uncollected and projected fees";
const BUILD: &str = "Yes: swaps, bridges, lending and LP transactions, tried out first, signed by the user";
const LIVE: &str = "Pool prices as server-sent events; alerts for prices, pool APR and LP ranges by webhook or Telegram";
const MCP: &str = "Yes, the same tools as REST";

pub const API_COMPETITORS: &[ApiComp] = &[
    ApiComp {
        slug: "zapper",
        name: "Zapper",
        title: "Zapper API Alternative and Migration Guide",
        desc: "Zapper closed its API on August 3, 2026. Move to the free BTB Finance API: steps, every query and field side by side, code to copy, and what is missing.",
        card: "Closed on August 3, 2026. What each query becomes here.",
        answer: "Zapper closed on August 3, 2026: the website, the phone apps and the API. BTB Finance is a free replacement for its token balances, DeFi positions, net worth and prices, over REST or MCP. It does not replace Zapper's NFT data, price charts or readable transaction history.",
        rows: &[
            ("Status", "Closed on August 3, 2026", "Running"),
            ("Price", "Was paid with credits", FREE),
            ("API style", "GraphQL", "REST and MCP"),
            ("Token balances", "Yes, until it closed", TOKENS),
            ("DeFi positions", "Yes, until it closed", DEFI),
            ("Transaction history", "Yes, with readable descriptions", ACTIVITY),
            ("NFTs", "Yes, until it closed", "No"),
        ],
        map: &[
            ("portfolioV2.tokenBalances", "GET /api/v1/wallets/{address}/tokens"),
            ("portfolioV2.appBalances", "GET /api/v1/wallets/{address}/portfolio for lending, vaults and staking; /positions for LP"),
            ("totalBalanceUSD", "GET /api/v1/wallets/{address}/overview"),
            ("transactionHistoryV2", "GET /api/v1/wallets/{address}/activity (transfers, without descriptions)"),
            ("fungibleTokenV2.priceData", "GET /api/v1/prices/{chain}/{token}"),
            ("search", "GET /api/v1/tokens/find?query={text}"),
            ("priceData.priceTicks (charts)", NONE),
            ("portfolioV2.nftBalances", NONE),
        ],
        code: &[
            (
                "Token balances",
                r#"query ($addresses: [Address!]!) {
  portfolioV2(addresses: $addresses) {
    tokenBalances {
      totalBalanceUSD
      byToken(first: 25) {
        edges { node { symbol balance balanceUSD network { name } } }
      }
    }
  }
}"#,
                r#"const wallet = "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045";
const url = `https://btb.finance/api/v1/wallets/${wallet}/tokens`;
const { totalUsd, tokens } = await (await fetch(url)).json();

for (const t of tokens)
  console.log(t.symbol, t.balance, t.usd, t.chain);"#,
            ),
            (
                "DeFi positions",
                r#"query ($addresses: [Address!]!) {
  portfolioV2(addresses: $addresses) {
    appBalances {
      byApp(first: 25) {
        edges { node { balanceUSD app { displayName } network { name } } }
      }
    }
  }
}"#,
                r#"const wallet = "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045";
const url = `https://btb.finance/api/v1/wallets/${wallet}/portfolio`;
const { protocols } = await (await fetch(url)).json();

// Coins that only lie in the wallet are in /tokens already.
const plain = ["token", "stablecoin"];
for (const app of protocols)
  for (const p of app.positions.filter((p) => !plain.includes(p.kind)))
    console.log(app.protocol, p.chain, p.kind, p.name, p.usd);"#,
            ),
            (
                "Token price",
                r#"query ($address: Address!, $chainId: Int!) {
  fungibleTokenV2(address: $address, chainId: $chainId) {
    symbol
    priceData { price }
  }
}"#,
                r#"const token = "0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2";
const url = `https://btb.finance/api/v1/prices/ethereum/${token}`;
const { symbol, priceUsd, confidence } = await (await fetch(url)).json();"#,
            ),
        ],
        gaps: &["NFT holdings and collections", "Price charts for a token", "Transaction history in plain words"],
        faq: &[
            ("Is the Zapper API still working?", "No. Zapper closed its website, phone apps and API on August 3, 2026. It announced this on July 8, 2026."),
            ("What is a free alternative to the Zapper API?", "BTB Finance has a free REST API and MCP server for token balances, DeFi positions, LP positions, net worth and prices. It needs no key for 20 calls a minute. Zapper itself sent its API customers to Zerion, which also covers NFTs and price charts."),
            ("What can I use instead of the Zapper app?", "Open btb.finance/portfolio and enter any wallet address. It shows tokens, DeFi positions and LP positions for free, without connecting a wallet."),
        ],
        source: "Zapper's closing notice on zapper.xyz, and its GraphQL names as listed in Zerion's migration guide",
        checked: "2027-01-01",
    },
    ApiComp {
        slug: "dune-sim",
        name: "Dune SIM",
        title: "Dune SIM API Alternative After the Shutdown",
        desc: "Dune closed the SIM API on August 1, 2026. What SIM balances, activity and DeFi positions become on the free BTB Finance API, and what BTB does not have.",
        card: "Closed on August 1, 2026. Balances, activity and DeFi positions here.",
        answer: "Dune closed SIM on August 1, 2026. BTB Finance is a free replacement for its balances, DeFi positions and token prices, over REST or MCP. SIM covered more EVM chains (60+ against about 40), and its collectibles and decoded activity have no match here.",
        rows: &[
            ("Status", "Closed on August 1, 2026", "Running"),
            ("Price", "Was paid with compute units", FREE),
            ("Token balances", "60+ EVM chains and Solana", TOKENS),
            ("DeFi positions", "Yes, until it closed", DEFI),
            ("Activity", "Yes, until it closed", ACTIVITY),
            ("NFTs", "Yes (collectibles)", "No"),
            ("Ready to sign transactions", "No, it was a data API", BUILD),
        ],
        map: &[
            ("EVM balances", "GET /api/v1/wallets/{address}/tokens"),
            ("Solana (SVM) balances", "GET /api/v1/wallets/{address}/tokens with the Solana address"),
            ("DeFi positions", "GET /api/v1/wallets/{address}/portfolio for lending, vaults and staking; /positions for LP"),
            ("Activity", "GET /api/v1/wallets/{address}/activity (transfers only)"),
            ("Token info and price", "GET /api/v1/prices/{chain}/{token}"),
            ("Collectibles", NONE),
        ],
        code: &[],
        gaps: &["NFT holdings (collectibles)", "Activity decoded into swaps, approvals and contract calls", "About 20 of the smaller EVM chains"],
        faq: &[
            ("Is Dune SIM shut down?", "Yes. Dune stopped new signups on May 18, 2026 and closed SIM on August 1, 2026. Dune's own SQL platform goes on."),
            ("What is a free alternative to the Dune SIM API?", "BTB Finance has a free REST API and MCP server for wallet balances, DeFi positions and prices on about 40 EVM chains and Solana. It needs no key for 20 calls a minute, or 120 with a free key."),
        ],
        source: "Dune's post \"Sunsetting Sim\" and Moralis's SIM migration guide for the number of chains",
        checked: DAY,
    },
    ApiComp {
        slug: "onebalance",
        name: "OneBalance",
        title: "OneBalance API Alternative After the Shutdown",
        desc: "The OneBalance Toolkit API ended on May 18, 2026. What aggregated balances, history and cross-chain swaps become on the free BTB Finance API, and what has no match.",
        card: "Toolkit API ended on May 18, 2026. Balances, swaps and bridges here.",
        answer: "The OneBalance Toolkit API ended on May 18, 2026. BTB Finance is a free replacement for reading a wallet's balances over many chains, and for building the swap or bridge that moves them. It does not have OneBalance's resource locks: the user signs each transaction from their own wallet.",
        rows: &[
            ("Status", "Toolkit API ended on May 18, 2026", "Running"),
            ("Price", "No longer sold", FREE),
            ("Balances", "One asset summed over chains", TOKENS),
            ("DeFi positions", "No", DEFI),
            ("History", "Transactions made through OneBalance", ACTIVITY),
            ("Moving funds between chains", "One balance spent anywhere", "A bridge or swap transaction the user signs"),
            ("Resource locks", "Yes, until it ended", "No"),
        ],
        map: &[
            ("balances/aggregated-balance", "GET /api/v1/wallets/{address}/tokens (one row per chain, add up the same token yourself)"),
            ("status/get-tx-history", "GET /api/v1/wallets/{address}/activity"),
            ("assets/list", "GET /api/v1/tokens/catalog?chain={chain}"),
            ("Quote and execute a swap", "POST /api/v1/build/swap"),
            ("Quote and execute across chains", "POST /api/v1/build/bridge, then GET /api/v1/bridge/status/{hash}"),
            ("Resource locks", NONE),
        ],
        code: &[],
        gaps: &["Resource locks, so an app could spend from any chain at once", "One balance per asset already summed over chains"],
        faq: &[
            ("Is the OneBalance API still available?", "No. OneBalance's documentation says the Toolkit API was deprecated on May 18, 2026. The company now builds a different product for institutions."),
            ("What can replace OneBalance?", "For balances and for swap and bridge transactions, BTB Finance is free over REST and MCP. For spending one balance on every chain at once you need a chain abstraction service, which BTB is not."),
        ],
        source: "docs.onebalance.io, and its endpoint names as listed in Zerion's migration guide",
        checked: DAY,
    },
    ApiComp {
        slug: "mobula",
        name: "Mobula",
        title: "Free Mobula API Alternative",
        desc: "Mobula's technology was bought by fomo in August 2026. Its API plans ($0 to $400 a month) against the free BTB Finance API: portfolio, DeFi positions, PnL, prices and price charts.",
        card: "Technology bought by fomo in August 2026. Plans from $50 a month.",
        answer: "Mobula is stronger for trading data: PnL per token, trades, price candles and live streams. BTB Finance is stronger for DeFi: free wallet positions, pools, yields and ready to sign transactions. The app fomo bought Mobula's technology on August 31, 2026. We found no notice that the API will close, so ask Mobula about its plans before you build on it.",
        rows: &[
            ("Status", "Running; technology bought by fomo on August 31, 2026", "Running"),
            ("Free plan", "10,000 credits a month, 1 call a second", FREE),
            ("Paid plans", "$50 a month (125,000 credits), $400 a month (1.25 million), Enterprise from $750", "No subscription; $0.01 for most calls past the free limit"),
            ("Token balances", "Yes, 1 credit per chain", TOKENS),
            ("DeFi positions", "Yes, 10 credits a call", DEFI),
            ("PnL", "Per token, with buys and sells", PNL),
            ("Price history", "Yes, with candles", "No"),
            ("Live streams", "WebSocket, from $400 a month", LIVE),
            ("Pools, yields and risk grades", "Market data for pairs", "Yes: pool APR, range simulation, lending and staking rates"),
        ],
        map: &[
            ("wallet/portfolio, wallet/holdings", "GET /api/v1/wallets/{address}/tokens"),
            ("wallet/defi-positions", "GET /api/v1/wallets/{address}/portfolio for lending, vaults and staking; /positions for LP"),
            ("wallet/activity, wallet/transactions", "GET /api/v1/wallets/{address}/activity (transfers only)"),
            ("token/price, market/data", "GET /api/v1/prices/{chain}/{token}"),
            ("fast-search", "GET /api/v1/tokens/find?query={text}"),
            ("wallet/positions (PnL per token)", NONE),
            ("wallet/history, token/price-history", NONE),
            ("wallet/nfts", NONE),
        ],
        code: &[],
        gaps: &["PnL for each token a wallet traded", "Price history and candles", "Every trade, live over WebSocket", "NFT holdings"],
        faq: &[
            ("Is the Mobula API shutting down?", "We found no such notice on 2026-12-30. The app fomo bought Mobula's software on August 31, 2026, and part of the team moved there. Ask Mobula before you start something new on it."),
            ("How much does the Mobula API cost?", "The free plan has 10,000 credits a month at 1 call a second. Start-up is $50 a month, Growth is $400 a month and Enterprise starts at $750 (checked 2026-12-30)."),
            ("What is a free alternative to Mobula?", "For wallet balances, DeFi positions, pools and yields, BTB Finance is free with no monthly cap. For candles, trades and PnL per token, stay with a trading data provider."),
        ],
        source: "docs.mobula.io/pricing, and Axios on the sale to fomo",
        checked: DAY,
    },
    ApiComp {
        slug: "debank",
        name: "DeBank Cloud",
        title: "Free DeBank API Alternative",
        desc: "DeBank Cloud sells 1 million units for 200 USDC. The free BTB Finance API against DeBank for wallet balances, DeFi positions, NFTs, history and Solana, with what each one lacks.",
        card: "200 USDC for 1 million units. BTB is free and reads Solana.",
        answer: "DeBank covers more EVM chains and protocols than BTB Finance, and has NFTs and decoded history. BTB is free, reads Solana as well, works as an MCP server, and builds the transactions to act on what it finds. DeBank sells its API in units: 1 million for 200 USDC.",
        rows: &[
            ("Price", "200 USDC for 1 million units", FREE),
            ("Speed limit", "100 calls a second on the Pro plan", "120 calls a minute with a free key"),
            ("Token balances", "EVM chains, more than BTB", TOKENS),
            ("DeFi positions", "Its main strength: a long list of EVM protocols", DEFI),
            ("Solana", "No, EVM only", "Yes"),
            ("Transaction history", "Yes, decoded", ACTIVITY),
            ("NFTs", "Yes", "No"),
            ("Pool APR, range simulation, yield comparison", "No", "Yes"),
            ("Ready to sign transactions", "Not in its data API", BUILD),
        ],
        map: &[
            ("user/all_token_list", "GET /api/v1/wallets/{address}/tokens"),
            ("user/all_complex_protocol_list", "GET /api/v1/wallets/{address}/portfolio for lending, vaults and staking; /positions for LP"),
            ("user/total_balance", "GET /api/v1/wallets/{address}/overview"),
            ("user/history_list", "GET /api/v1/wallets/{address}/activity (transfers only)"),
            ("user/token_authorized_list", "GET /api/v1/wallet/approvals/{chain}/{address}"),
            ("user/nft_list", NONE),
        ],
        code: &[],
        gaps: &["More EVM chains and many more protocols", "NFT holdings", "Decoded transaction history", "Up to 100 calls a second on a paid plan"],
        faq: &[
            ("How much does the DeBank API cost?", "DeBank Cloud sells 1 million units for 200 USDC, and each call uses some units (checked 2026-12-30)."),
            ("Is there a free alternative to the DeBank API?", "BTB Finance is free for 20 calls a minute without a key, or 120 with a free key. It covers token balances, lending, vaults, staking and LP positions, with fewer protocols than DeBank."),
            ("Does the DeBank API support Solana?", "No, it covers EVM chains. BTB Finance reads EVM and Solana wallets with the same call."),
        ],
        source: "cloud.debank.com and docs.cloud.debank.com",
        checked: DAY,
    },
    ApiComp {
        slug: "moralis",
        name: "Moralis",
        title: "Free Moralis API Alternative",
        desc: "Moralis has no self-serve free plan and starts at $149 a month, billed yearly. The free BTB Finance API against Moralis for wallets, DeFi positions, PnL, NFTs, streams and MCP.",
        card: "From $149 a month, billed yearly. No self-serve free plan.",
        answer: "Moralis no longer has a self-serve free plan: it starts at $149 a month, billed yearly. BTB Finance is free for wallet balances, DeFi and LP positions, pools and yields. Moralis is the better choice for NFTs, full decoded history, PnL per token and live streams.",
        rows: &[
            ("Free plan", "None to sign up for; a trial on request", FREE),
            ("Paid plans", "Starter $149 a month with 2 million compute units, Pro $249 with 100 million, billed yearly", "No subscription; $0.01 for most calls past the free limit"),
            ("Speed limit", "40 calls a second on Starter, 80 on Pro", "120 calls a minute with a free key"),
            ("Token balances", "Yes", TOKENS),
            ("DeFi positions", "EVM protocols", DEFI),
            ("PnL", "Per token", PNL),
            ("Transaction history", "Yes, decoded, with NFTs and approvals", ACTIVITY),
            ("NFTs", "Yes, with floor prices", "No"),
            ("Live streams", "Yes, by webhook for any address or contract", LIVE),
            ("Pool APR, range simulation, yield comparison", "No", "Yes"),
            ("MCP server for AI agents", "Yes, with a Moralis key", MCP),
            ("Ready to sign transactions", "No, it is a data API", BUILD),
        ],
        map: &[],
        code: &[],
        gaps: &["NFT data", "Streams that watch any address or contract", "Full decoded wallet history", "PnL for each token a wallet traded", "RPC nodes"],
        faq: &[
            ("Does Moralis still have a free plan?", "No. Its documentation says there is no self-serve free plan; you can ask the team for a trial (checked 2026-12-30)."),
            ("What is a free alternative to Moralis?", "For wallet balances, DeFi positions, LP positions, pools and yields, BTB Finance is free over REST and MCP with no monthly cap. It has no NFT data and no address streams."),
        ],
        source: "moralis.com/pricing and docs.moralis.com",
        checked: DAY,
    },
    ApiComp {
        slug: "goldrush",
        name: "GoldRush (Covalent)",
        title: "Free GoldRush (Covalent) API Alternative",
        desc: "GoldRush by Covalent costs $10 to $250 a month after a 14 day trial. The free BTB Finance API against GoldRush for balances, transactions, NFTs, DeFi positions and MCP.",
        card: "From $10 a month after a 14 day trial. 100+ chains.",
        answer: "GoldRush, the API of Covalent, is the better choice for raw history: balances, transactions and NFTs on 100+ chains. BTB Finance is the better choice for live DeFi: positions with their health and range, pools, yields and ready to sign transactions. GoldRush costs $10 to $250 a month after a 14 day trial; BTB is free.",
        rows: &[
            ("Free plan", "14 day trial with 1,000 credits", FREE),
            ("Paid plans", "$10 a month (10,000 credits), $250 a month (300,000 credits)", "No subscription; $0.01 for most calls past the free limit"),
            ("Speed limit", "2 calls a second, 50 on the $250 plan", "120 calls a minute with a free key"),
            ("Chains", "100+", TOKENS),
            ("Transactions", "Full history", ACTIVITY),
            ("NFTs", "Yes", "No"),
            ("Lending health, LP ranges, uncollected fees", "Not its focus", "Yes"),
            ("Pool APR, range simulation, yield comparison", "Not its focus", "Yes"),
            ("MCP server for AI agents", "Yes, with a GoldRush key", MCP),
            ("Ready to sign transactions", "No, it is a data API", BUILD),
        ],
        map: &[],
        code: &[],
        gaps: &["More than twice as many chains", "The full transaction history of a wallet", "NFT ownership"],
        faq: &[
            ("Is GoldRush the same as Covalent?", "Yes. GoldRush is the name of Covalent's data API."),
            ("Is the GoldRush API free?", "Only for a 14 day trial with 1,000 credits. After that it is $10 a month for 10,000 credits or $250 a month for 300,000 (checked 2026-12-30)."),
            ("What is a free alternative to Covalent?", "BTB Finance is free for wallet balances, DeFi positions, LP positions, pools and yields on about 40 EVM chains and Solana. For full history or NFTs, GoldRush does more."),
        ],
        source: "goldrush.dev/pricing and goldrush.dev/docs",
        checked: DAY,
    },
    ApiComp {
        slug: "allium",
        name: "Allium",
        title: "Free Allium API Alternative",
        desc: "Allium offers realtime wallet APIs, PnL and SQL over 150+ chains, from $200 a month after 20,000 free credits. How it compares with the free BTB Finance API.",
        card: "20,000 free credits, then from $200 a month. SQL over 150+ chains.",
        answer: "Allium is built for companies: SQL over the history of 150+ chains, plus realtime balances, prices and PnL. BTB Finance is a free API for live DeFi: wallet positions, pools, yields and ready to sign transactions. If you need years of history in a data warehouse, use Allium.",
        rows: &[
            ("Free plan", "20,000 credits to start", FREE),
            ("Paid plans", "From $200 a month", "No subscription; $0.01 for most calls past the free limit"),
            ("Pay for each call without an account", "$0.02 for prices, $0.03 for balances, transactions and PnL", "$0.01 for most calls, past the free limit (x402)"),
            ("Realtime wallet data", "20+ chains", TOKENS),
            ("DeFi positions", "19 chains: LP, lending, staking and perpetuals", DEFI),
            ("PnL", "Per wallet and per token, also in the past", PNL),
            ("SQL over history", "Yes, 150+ chains", "No"),
            ("Pool APR, range simulation, yield comparison", "Write your own SQL", "Yes, ready made"),
            ("MCP server for AI agents", "Yes, with an Allium account", MCP),
            ("Ready to sign transactions", "No, it is a data API", BUILD),
        ],
        map: &[],
        code: &[],
        gaps: &["SQL over years of chain history", "PnL for each token, now and in the past", "Price history", "Data feeds into your own warehouse", "Support contracts for companies"],
        faq: &[
            ("How much does Allium cost?", "Allium's site lists 20,000 free credits and paid plans from $200 a month (checked 2026-12-30)."),
            ("What is a free alternative to Allium?", "For live wallet balances, DeFi positions, pools and yields, BTB Finance is free over REST and MCP. It does not replace Allium's SQL or its history."),
        ],
        source: "allium.so and docs.allium.so",
        checked: DAY,
    },
    ApiComp {
        slug: "zerion",
        name: "Zerion API",
        title: "Free Zerion API Alternative",
        desc: "Zerion API is free for 2,000 calls a day, then from $149 a month. How it compares with the free BTB Finance API for wallets, DeFi and LP positions, PnL, NFTs, pools and yields.",
        card: "2,000 free calls a day, then from $149 a month. Strong on history and PnL.",
        answer: "Zerion is the better choice for a wallet app: decoded history, PnL, charts, NFTs and webhooks for any wallet. BTB Finance is the better choice for DeFi: pools with their APR, yields, LP ranges and lending health, next to the wallet's balances. Both have a free plan; Zerion's paid plans start at $149 a month.",
        rows: &[
            ("Free plan", "2,000 calls a day at 3 a second; DeFi positions, charts and PnL may use a quarter of that", FREE),
            ("Paid plans", "$149 a month (250,000 calls), $499 a month (1 million calls); less when billed yearly", "No subscription; $0.01 for most calls past the free limit"),
            ("Token balances", "39 chains, with Solana", TOKENS),
            ("DeFi positions", "Yes, in the same call as tokens", DEFI),
            ("PnL", "Per wallet and per token", PNL),
            ("Transaction history", "Yes, decoded", ACTIVITY),
            ("NFTs", "Yes", "No"),
            ("Webhooks", "Yes, for the transactions of any wallet", LIVE),
            ("Pool APR, range simulation, yield comparison", "Not in its API reference", "Yes"),
            ("MCP server for AI agents", "For its documentation; a command line tool for wallet data", MCP),
            ("Ready to sign transactions", "Swaps and bridges", BUILD),
        ],
        map: &[
            ("wallets/{address}/positions, only_simple", "GET /api/v1/wallets/{address}/tokens"),
            ("wallets/{address}/positions, only_complex", "GET /api/v1/wallets/{address}/portfolio for lending, vaults and staking; /positions for LP"),
            ("wallets/{address}/portfolio", "GET /api/v1/wallets/{address}/overview"),
            ("wallets/{address}/transactions", "GET /api/v1/wallets/{address}/activity (transfers only)"),
            ("wallets/{address}/pnl", NONE),
            ("wallets/{address}/charts", NONE),
            ("wallets/{address}/nft-positions", NONE),
        ],
        code: &[],
        gaps: &["PnL for a wallet and for each token", "Charts of a wallet's value and of token prices", "Decoded transaction history", "NFT holdings", "Webhooks for any wallet, and Kafka streams"],
        faq: &[
            ("Is the Zerion API free?", "It has a free Developer plan with 2,000 calls a day at 3 calls a second. Paid plans are $149 and $499 a month, or $119 and $399 billed yearly (checked 2026-12-30)."),
            ("What is a free alternative to the Zerion API?", "For token balances, DeFi positions, LP positions, pools and yields, BTB Finance is free over REST and MCP with no monthly cap. For PnL, NFTs, charts and decoded history, Zerion does more."),
        ],
        source: "zerion.io/api and developers.zerion.io",
        checked: DAY,
    },
    ApiComp {
        slug: "octav",
        name: "Octav",
        title: "Free Octav API Alternative",
        desc: "Octav sells API credits from $10 for 400 calls. How it compares with the free BTB Finance API for DeFi positions, net worth history, transactions, pools and yields.",
        card: "$0.025 for most calls. Built for funds, reports and accounting.",
        answer: "Octav is built for funds and accountants: net worth on past days, labelled transactions, and positions in options and perpetuals. BTB Finance is a free API for live DeFi: wallet positions, pools, yields and ready to sign transactions. Most Octav calls cost one credit, which is $0.020 to $0.025.",
        rows: &[
            ("Free plan", "The app is free to look up a wallet; the API needs credits", FREE),
            ("Paid plans", "$10 for 400 credits, up to $20,000 for 1 million; credits do not expire", "No subscription; $0.01 for most calls past the free limit"),
            ("Pay for each call without an account", "0.025 USDC (x402), on nine of its calls", "$0.01 for most calls, past the free limit (x402)"),
            ("Speed limit", "360 calls a minute", "120 calls a minute with a free key"),
            ("Chains", "75+, with Solana", TOKENS),
            ("DeFi positions", "Its main strength, with options and perpetuals", DEFI),
            ("Transaction history", "Yes, labelled by type and protocol", ACTIVITY),
            ("Net worth on past days", "Yes, from daily snapshots", "No"),
            ("Pool APR, range simulation, yield comparison", "Not in its API reference", "Yes"),
            ("MCP server for AI agents", "Yes", MCP),
            ("Ready to sign transactions", "No, its data calls are read only", BUILD),
        ],
        map: &[
            ("/v1/portfolio", "GET /api/v1/wallets/{address}/portfolio for tokens, lending, vaults and staking; /positions for LP"),
            ("/v1/nav", "GET /api/v1/wallets/{address}/overview"),
            ("/v1/transactions", "GET /api/v1/wallets/{address}/activity (transfers only)"),
            ("/v1/historical", NONE),
        ],
        code: &[],
        gaps: &["Net worth and holdings on past days", "Labelled transactions for accounting", "Positions in options", "More chains", "SOC 2 reports for companies"],
        faq: &[
            ("How much does the Octav API cost?", "Credits cost $0.025 each, or $0.020 when you buy 1 million. Most calls use one credit, and the smallest pack is $10 (checked 2026-12-30)."),
            ("What is a free alternative to the Octav API?", "For live balances, DeFi positions, LP positions, pools and yields, BTB Finance is free over REST and MCP. It does not keep past net worth and does not label transactions for accounting."),
        ],
        source: "docs.octav.fi and octav.fi",
        checked: DAY,
    },
    ApiComp {
        slug: "codex",
        name: "Codex",
        title: "Free Codex.io API Alternative for DeFi",
        desc: "Codex (codex.io) sells token prices, charts and trades from $360 a month. How it compares with the free BTB Finance API for prices, pools, yields and wallet positions.",
        card: "Token charts and trades on 80+ networks, from $360 a month.",
        answer: "Codex (codex.io, not OpenAI Codex) is the better choice for a trading app: live charts, trades, new launches and trader PnL on 80+ networks. BTB Finance is the better choice for DeFi: lending, vaults, LP positions, pool APR and yields, free. Many apps need both kinds of data.",
        rows: &[
            ("Free plan", "10,000 compute units a month at 5 calls a second, after paying $1 once", FREE),
            ("Paid plans", "From $360 a month (3 million compute units)", "No subscription; $0.01 for most calls past the free limit"),
            ("API style", "GraphQL and WebSocket", "REST and MCP"),
            ("Token prices", "Yes, with charts and every trade", "Current prices from on-chain pools, no charts"),
            ("Token balances", "Yes", TOKENS),
            ("Lending, vault and LP positions", "Not in its API reference", DEFI),
            ("Trader PnL", "Yes, for any wallet", PNL),
            ("Prediction markets", "Polymarket and Kalshi", "No"),
            ("Pool APR, range simulation, yield comparison", "Not in its API reference", "Yes"),
            ("MCP server for AI agents", "For its documentation", MCP),
            ("Ready to sign transactions", "Not in its API reference", BUILD),
        ],
        map: &[
            ("getTokenPrices", "GET /api/v1/prices/{chain}/{token}"),
            ("balances", "GET /api/v1/wallets/{address}/tokens"),
            ("filterTokens with a phrase", "GET /api/v1/tokens/find?query={text}"),
            ("getBars (charts)", NONE),
        ],
        code: &[],
        gaps: &["Candles and every trade, live over WebSocket", "PnL and rankings of traders", "New launches as they happen", "Prediction markets", "More networks"],
        faq: &[
            ("How much does the Codex API cost?", "The smallest plan is free after a one time $1, with 10,000 compute units a month. The Growth plan starts at $360 a month for 3 million (checked 2026-12-30)."),
            ("Is Codex.io the same as OpenAI Codex?", "No. Codex.io is an API for token and trading data. OpenAI Codex is a coding agent."),
            ("What is a free alternative to Codex.io?", "For current prices, wallet balances, DeFi positions, pools and yields, BTB Finance is free. For candles, trades and trader PnL, stay with Codex or another trading data provider."),
        ],
        source: "codex.io/pricing and docs.codex.io",
        checked: DAY,
    },
    ApiComp {
        slug: "bitquery",
        name: "Bitquery",
        title: "Free Bitquery API Alternative for DeFi",
        desc: "Bitquery sells raw blockchain data over GraphQL after a 7 day trial. How it compares with the free BTB Finance API for wallet positions, pools, yields and prices.",
        card: "Raw trades and transfers over GraphQL. 7 day trial, then paid.",
        answer: "Bitquery is the better choice for raw data: every trade, transfer and event, live or in the past, that you query yourself with GraphQL. BTB Finance gives ready answers about DeFi: what a wallet holds in lending, vaults and pools, what a pool pays, and where a coin earns most. It is free; Bitquery is paid after a 7 day trial.",
        rows: &[
            ("Free plan", "7 day trial with 1,000 points", FREE),
            ("Paid plans", "Personal $29, Pro $69 and Scale $199 a month, billed yearly", "No subscription; $0.01 for most calls past the free limit"),
            ("Speed limit", "30 calls a minute on Personal, 90 on Pro, 240 on Scale", "120 calls a minute with a free key"),
            ("API style", "GraphQL, WebSocket and Kafka", "REST and MCP"),
            ("Chains", "28, with Bitcoin; 10 of them in the normal plans", TOKENS),
            ("Trades and transfers", "All of them, live", ACTIVITY),
            ("Older history", "Yes, a paid extra for each chain", "No"),
            ("Lending, vault and LP positions with values", "Write your own queries", DEFI),
            ("Pool APR, range simulation, yield comparison", "Write your own queries", "Yes, ready made"),
            ("MCP server for AI agents", "Yes, paid with its own credits", MCP),
            ("Ready to sign transactions", "No, it is a data API", BUILD),
        ],
        map: &[],
        code: &[],
        gaps: &["Every trade, transfer and event, live over WebSocket", "Raw history, also as files to download", "Token candles", "Bitcoin and other chains without smart contracts", "Prediction market data"],
        faq: &[
            ("Is the Bitquery API free?", "Only for a 7 day trial with 1,000 points. After that, plans start at $29 a month billed yearly, and older history costs extra (checked 2026-12-30)."),
            ("What is a free alternative to Bitquery?", "For wallet balances, DeFi positions, pools, yields and current prices, BTB Finance is free over REST and MCP. For raw trades and history, Bitquery does more."),
        ],
        source: "bitquery.io/pricing and docs.bitquery.io",
        checked: DAY,
    },
];

/// The way from Zapper in order, then its field names beside ours (read from real answers on 2027-01-01).
const ZAPPER_MOVE: &str = r#"<h2>How to move from Zapper, step by step</h2><ol>
<li>List the Zapper queries your app uses and find each one in the table below.</li>
<li>Try the new call in your browser. You need no key for 20 calls a minute.</li>
<li>Get a <a href="/account">free key</a> and send it as <code>x-api-key</code>. That gives you 120 calls a minute.</li>
<li>Replace the query with the call. One call reads one wallet, so send one call for each address.</li>
<li>Rename the fields with the second table. There are no <code>edges</code> and <code>node</code> to unwrap.</li>
<li>Compare one wallet you know well before you switch everyone over.</li>
</ol>
<p>Do not add the total of <code>/portfolio</code> to the total of <code>/tokens</code>. Stablecoins and protocol coins in the wallet are in both, and would count twice.</p>"#;
const ZAPPER_FIELDS: &str = r#"<h2>Field names, side by side</h2><div class="tbl"><table><thead><tr><th>Zapper</th><th>BTB Finance</th></tr></thead><tbody>
<tr><td>byToken: symbol, name, decimals</td><td>tokens[]: the same names</td></tr>
<tr><td>byToken: tokenAddress</td><td>tokens[].address</td></tr>
<tr><td>byToken: balance (number)</td><td>tokens[].balance (text, so no digits are lost)</td></tr>
<tr><td>byToken: price, balanceUSD</td><td>tokens[].priceUsd, tokens[].usd</td></tr>
<tr><td>byToken: network.name, network.chainId</td><td>tokens[].chain, tokens[].chainId</td></tr>
<tr><td>tokenBalances.totalBalanceUSD</td><td>totalUsd of /tokens</td></tr>
<tr><td>byApp: app.displayName, app.slug</td><td>protocols[].protocol, protocols[].slug</td></tr>
<tr><td>byApp: balanceUSD</td><td>protocols[].usd</td></tr>
<tr><td>byApp: network</td><td>protocols[].positions[].chain</td></tr>
<tr><td>transaction.hash, transaction.timestamp</td><td>transfers[].hash, transfers[].time (ISO date, not milliseconds)</td></tr>
<tr><td>The sign of a token amount in deltas</td><td>transfers[].direction: in or out</td></tr>
<tr><td>interpretation.processedDescription</td><td>Not here</td></tr>
</tbody></table></div>"#;

pub fn render(slug: &str) -> Option<String> {
    let c = API_COMPETITORS.iter().find(|c| c.slug == slug)?;
    let canon = format!("/vs/{}", c.slug);
    let mut pg = Page::new(c.title, "developers", None);
    pg.desc = Some(c.desc);
    pg.canonical = Some(&canon);
    let name = esc(c.name);
    let rows: String = c.rows.iter().map(|(f, them, us)| format!(r#"<tr><td><b>{}</b></td><td>{}</td><td class="hi">{}</td></tr>"#, esc(f), esc(them), esc(us))).collect();
    let map = if c.map.is_empty() {
        String::new()
    } else {
        let rows: String = c.map.iter().map(|(from, to)| format!("<tr><td>{}</td><td>{}</td></tr>", esc(from), esc(to))).collect();
        format!(r#"<h2>Move from {name} to BTB</h2><div class="tbl"><table><thead><tr><th>{name}</th><th>BTB Finance</th></tr></thead><tbody>{rows}</tbody></table></div>"#)
    };
    let map = if c.slug == "zapper" { format!("{ZAPPER_MOVE}{map}{ZAPPER_FIELDS}") } else { map };
    let code: String = c.code.iter().map(|(what, from, to)| format!("<h3>{}</h3><p>{name}</p><pre>{}</pre><p>BTB Finance</p><pre>{}</pre>", esc(what), esc(from), esc(to))).collect();
    let code = if code.is_empty() { code } else { format!("<h2>The same call, before and after</h2>{code}") };
    let has = if ["Closed", "ended"].iter().any(|w| c.rows[0].1.contains(w)) { "had" } else { "has" };
    let gaps: String = c.gaps.iter().map(|g| format!("<li>{}</li>", esc(g))).collect();
    let qs: String = c.faq.iter().map(|(q, a)| format!("<h3>{}</h3><p>{}</p>", esc(q), esc(a))).collect();
    let ld = json!({ "@context": "https://schema.org", "@type": "FAQPage", "mainEntity": c.faq.iter().map(|(q, a)| json!({ "@type": "Question", "name": q, "acceptedAnswer": { "@type": "Answer", "text": a } })).collect::<Vec<_>>() }).to_string().replace('<', "\\u003c");
    Some(pg.render(&format!(
        r#"{STYLE}<style>.seo :is(ul,ol){{color:var(--soft);font-size:var(--t-head);line-height:1.6;margin:0 0 14px;padding-left:20px}}.seo h3{{font-size:var(--t-head);font-weight:600;margin:14px 0 4px}}</style><script type="application/ld+json">{ld}</script><div class="seo">
<h1>{}</h1>
<p class="lede">{}</p>
<div class="acts"><a class="btn go" href="/account">Get a free key</a><a class="btn" href="/developers/reference">API reference</a><a class="btn" href="/portfolio">Look up a wallet</a></div>
<h2>{name} vs BTB Finance</h2>
<div class="tbl"><table><thead><tr><th>Feature</th><th>{name}</th><th class="hi">BTB Finance</th></tr></thead><tbody>{rows}</tbody></table></div>
{map}
{code}
<h2>Try it without a key</h2>
<pre># Tokens in a wallet, EVM or Solana
curl -s "https://btb.finance/api/v1/wallets/0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045/tokens"

# Lending, vaults and staking
curl -s "https://btb.finance/api/v1/wallets/0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045/portfolio"</pre>
<h2>What {name} {has} and BTB does not</h2>
<ul>{gaps}</ul>
<h2>Common questions</h2>{qs}
<p class="muted" style="font-size:var(--t-foot)">We make BTB Finance. Facts about {name} are from {}, checked on {}. {name} is a trademark of its owner and is not affiliated with BTB Finance.</p>
{}
</div>"#,
        esc(c.title), esc(c.answer), esc(c.source), c.checked, seo_links(&canon)
    )))
}

/// The cards of the hub.
pub fn cards() -> String {
    API_COMPETITORS.iter().map(|c| format!(r#"<div class="card"><b><a href="/vs/{}">BTB vs {} &rarr;</a></b><span>{}</span></div>"#, c.slug, esc(c.name), esc(c.card))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_is_listed_honest_and_short_enough_for_search() {
        for c in API_COMPETITORS {
            let p = format!("/vs/{}", c.slug);
            assert!(legal::paths().any(|x| x == p) && legal::changed(&p).as_deref() == Some(c.checked), "{p} is not in the sitemap");
            assert!(!c.gaps.is_empty() && c.title.len() <= 60 && c.desc.len() <= 200, "{p}");
            let html = render(c.slug).unwrap();
            assert!(html.contains(&format!(r#"href="{p}""#)) && !html.to_lowercase().contains("opos") && !html.contains('\u{2014}'), "{p}");
        }
    }

    /// A page may only send people to calls the API has.
    #[test]
    fn every_call_in_a_move_table_is_in_the_api_reference() {
        let src = include_str!("../main.rs").to_string() + include_str!("../web.rs");
        for (from, to) in API_COMPETITORS.iter().flat_map(|c| c.map) {
            assert!(*to == NONE || to.contains("/api/v1/"), "{from}: {to}");
            for part in to.split_whitespace().filter(|w| w.starts_with("/api/v1/")) {
                let base = part.split(['?', ',', ';']).next().unwrap();
                let first = base.split('{').next().unwrap().trim_end_matches('/');
                assert!(src.contains(first), "{from}: {base}");
            }
        }
    }
}
