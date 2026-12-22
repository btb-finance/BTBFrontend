import { defineSchema, defineTable } from "convex/server";
import { v } from "convex/values";

export default defineSchema({
  // ── Token data ────────────────────────────────────────────────────────────

  // Merged token list from Uniswap, CoinGecko, Sushiswap — Ethereum mainnet only
  tokens: defineTable({
    address: v.string(),      // lowercase 0x…
    symbol: v.string(),
    name: v.string(),
    decimals: v.float64(),
    logoURI: v.optional(v.string()),
    source: v.string(),       // "core" | "uniswap" | "coingecko" | "sushiswap" | "gemini"
  }).index("by_address", ["address"]),

  // One row per wallet in a profile. `profileId` is the lowercase address of
  // the wallet that started the profile; every linked wallet shares it, so a
  // login with any of them resolves the whole set in one indexed read.
  profileLinks: defineTable({
    address: v.string(),        // lowercase 0x…
    profileId: v.string(),      // lowercase anchor address
    label: v.optional(v.string()),
    linkedAt: v.float64(),
    // Imported by address without a signature from that wallet: view only,
    // never treated as ownership, so the wallet can still start its own profile.
    watched: v.optional(v.boolean()),
  }).index("by_address", ["address"]).index("by_profile", ["profileId"]),

  // Agent chat history — one row per message, gated to 10M BTB holders.
  // Range alerts for LP positions. Gated: the wallet must hold ALERT_MIN_BTB,
  // verified on-chain when subscribing and re-verified by the checker so a
  // wallet that sold stops costing RPC reads. One row per position.
  positionAlerts: defineTable({
    address: v.string(),        // lowercase owner
    chainId: v.float64(),
    protocol: v.string(),
    tokenId: v.string(),
    label: v.string(),          // "WETH / USDC 0.05% on Base"
    active: v.boolean(),
    lastInRange: v.optional(v.boolean()),
    lastCheckedAt: v.optional(v.float64()),
    // Consecutive reads that threw. A position the chain keeps refusing is
    // dropped after MAX_READ_FAILURES so it stops costing RPC reads forever.
    failures: v.optional(v.float64()),
    createdAt: v.float64(),
  }).index("by_address", ["address"]).index("by_active", ["active"]),

  // Paid fast checks. Free alerts are read hourly; a wallet with `fast` on and
  // a balance is read every checker tick at FAST_CHECK_BTB per position read.
  // The balance is bookkeeping only: the BTB itself sits in the treasury.
  alertCredits: defineTable({
    address: v.string(),        // lowercase
    balance: v.float64(),       // BTB
    fast: v.boolean(),
    updatedAt: v.float64(),
  }).index("by_address", ["address"]).index("by_fast", ["fast"]),

  // Wallet sessions: one signature opens one, and the random token then
  // proves the wallet on every agent call without another signature.
  sessions: defineTable({
    token: v.string(),          // 32 random bytes, hex
    address: v.string(),        // lowercase
    expiresAt: v.float64(),
    createdAt: v.float64(),
    nonce: v.optional(v.string()), // the login code, so each signed login opens one session only
  }).index("by_token", ["token"]).index("by_address", ["address"]).index("by_nonce", ["nonce"]).index("by_expires", ["expiresAt"]),

  // Every credit ever made. `ref` is the deposit tx hash, or `payout:<id>`
  // for weekly rewards moved in; the unique lookup is what stops a pasted
  // transaction from being credited twice.
  // Token Scan results (convex/tokenScan.ts). One row per paid scan; the newest
  // row of a token is shown to everyone for 24 hours. `data` is the ScanResult
  // as JSON (a few KB). Rows older than 90 days are deleted by the daily cleanup.
  tokenScans: defineTable({
    chainId: v.float64(),
    token: v.string(),          // lowercase 0x…
    symbol: v.string(),
    score: v.float64(),
    data: v.string(),
    by: v.string(),             // wallet that paid
    createdAt: v.float64(),
  }).index("by_token", ["chainId", "token", "createdAt"]).index("by_created", ["createdAt"]),

  alertDeposits: defineTable({
    ref: v.string(),
    address: v.string(),
    amount: v.float64(),        // BTB
    source: v.string(),         // "tx" | "rewards" | "payment" | "grant"
    createdAt: v.float64(),
  }).index("by_ref", ["ref"]).index("by_address", ["address", "createdAt"]),

  // Web Push subscriptions per wallet (a wallet can have several devices).
  pushSubscriptions: defineTable({
    address: v.string(),
    endpoint: v.string(),
    p256dh: v.string(),
    auth: v.string(),
    userAgent: v.optional(v.string()),
    createdAt: v.float64(),
  }).index("by_address", ["address"]).index("by_endpoint", ["endpoint"]),

  // Alert inbox: what the app shows on open, for browsers without push
  // (wallet in-app browsers such as Trust Wallet and SafePal).
  alertEvents: defineTable({
    address: v.string(),
    kind: v.string(),           // "out" | "in"
    label: v.string(),
    message: v.string(),
    createdAt: v.float64(),
    readAt: v.optional(v.float64()),
  }).index("by_address", ["address", "createdAt"]).index("by_created", ["createdAt"]),

  // Auto-rebalance: one row per position moved into the owner's V6 wallet.
  // Each check is scheduled on its own at nextCheckAt; `gen` makes any older
  // scheduled check for the row a no-op once the row is rescheduled.
  autoRebalances: defineTable({
    address: v.string(),        // lowercase owner
    wallet: v.string(),         // lowercase V6 wallet holding the position
    chainId: v.float64(),
    positionManager: v.string(), // lowercase
    tokenId: v.string(),        // changes on every rebalance
    label: v.string(),          // "WETH / USDC on Base"
    gauge: v.optional(v.string()), // kept staked here across rebalances
    intervalMin: v.float64(),
    active: v.boolean(),
    // "watching" | "waiting" (out of range, waiting for the price to settle)
    // | "short" (out of range, balance too low to rebalance) | "paused" | "stopped"
    status: v.string(),
    note: v.optional(v.string()),
    lastInRange: v.optional(v.boolean()),
    lastCheckedAt: v.optional(v.float64()),
    lastRebalancedAt: v.optional(v.float64()),
    nextCheckAt: v.float64(),
    gen: v.float64(),
    checks: v.float64(),
    rebalances: v.float64(),
    // Auto-compound: collect the position's fees and add them back to it.
    compound: v.optional(v.boolean()),
    lastCompoundedAt: v.optional(v.float64()),
    lastRewardClaimAt: v.optional(v.float64()), // Alandale: last time the agent looked for signed LUTE rewards
    // Batched checks (convex/autoRebalanceBatch.ts): the pool the position is in, when a full check last read the
    // position, and whether the next check is a retry that must not be charged again.
    pool: v.optional(v.string()),
    lastFullAt: v.optional(v.float64()),
    retryNext: v.optional(v.boolean()),
    compounds: v.optional(v.float64()),
    spentBtb: v.float64(),
    failures: v.float64(),
    // The position as the last check read it (packPosition), so the app can
    // draw it at once and refresh the live figures behind it.
    snapshot: v.optional(v.string()),
    snapshotStaked: v.optional(v.boolean()),
    createdAt: v.float64(),
    updatedAt: v.float64(),
  }).index("by_address", ["address"]).index("by_active_next", ["active", "nextCheckAt"]),

  // Batched checker in shadow mode: each run's in-range answers compared with the full checks that ran just before.
  checkerShadow: defineTable({
    at: v.float64(),
    compared: v.float64(),
    agree: v.float64(),
    disagree: v.float64(),
    fastEligible: v.float64(),
    active: v.float64(),
    details: v.string(),        // up to 10 disagreements, JSON
  }).index("by_at", ["at"]),

  // App BTB balance top-ups paid in ETH or a stablecoin on any supported chain (convex/topUp.ts).
  topUpPayments: defineTable({
    chainId: v.float64(),
    txHash: v.string(),
    payer: v.string(),          // lowercase, the wallet credited
    paid: v.string(),           // e.g. "25 USDC" or "0.01 ETH"
    usd: v.float64(),
    btbPrice: v.float64(),      // USD per BTB it was credited at
    btb: v.float64(),           // BTB credited
    bought: v.boolean(),        // the treasury has bought this BTB on Ethereum
    createdAt: v.float64(),
  }).index("by_bought", ["bought"]).index("by_payer", ["payer", "createdAt"]),

  // Free-trial rebalances and compounds each owner has used (FREE_ACTIONS in total).
  autoTrials: defineTable({
    address: v.string(),        // lowercase owner
    used: v.float64(),
  }).index("by_address", ["address"]),

  // What the Rust auto management charged or did here (convex/autoMove.ts), once per ref.
  autoCharges: defineTable({
    ref: v.string(),
    address: v.string(),
    paid: v.boolean(),
    btb: v.float64(),
    createdAt: v.float64(),
  }).index("by_ref", ["ref"]),

  // One agent transaction in flight per chain, so two rebalances never race for a nonce.
  rebalanceLocks: defineTable({
    chainId: v.float64(),
    until: v.float64(),
  }).index("by_chain", ["chainId"]),

  // Free-text label per LP position, shared across the wallet's profile.
  positionTags: defineTable({
    address: v.string(),
    key: v.string(),            // `${chainId}:${protocol}:${tokenId}`
    tag: v.string(),
    updatedAt: v.float64(),
  }).index("by_address", ["address"]).index("by_address_key", ["address", "key"]),

  agentMessages: defineTable({
    walletAddress: v.string(),   // lowercase
    role: v.string(),            // "user" | "assistant"
    content: v.string(),
    createdAt: v.float64(),
  }).index("by_wallet", ["walletAddress", "createdAt"]),

  // Discover pool list, precomputed hourly by convex/discover.ts (single row).
  // `json` = { version, pools: EarnPool[], priceChange: Record<poolId, pct> }.
  discoverPools: defineTable({
    json: v.string(),
    updatedAt: v.float64(),
  }),
  // Discover, split so no document nears Convex's 1 MB limit: `top` is the first screen (the busiest pools, packed),
  // each chain's full list is a gzip file in storage (convex/discoverStore.ts).
  // Aero allocator (convex/aeroAllocator.ts): "snapshot" is every Base gauge with what it pays, read by the Allocate
  // page; "ledger" is the hourly fee record the pace is measured from, read only by the job; "top" is where the best
  // allocators (dromos.kitchen's 7-day ranking) sit now.
  aeroAllocator: defineTable({
    key: v.string(),
    json: v.string(),
    updatedAt: v.float64(),
  }).index("by_key", ["key"]),

  discoverIndex: defineTable({
    top: v.string(),
    chains: v.array(v.object({ chain: v.string(), file: v.id("_storage"), count: v.float64() })),
    total: v.float64(),
    updatedAt: v.float64(),
  }),

  // Token logo per chain and address, filled from GeckoTerminal after each
  // Discover refresh so pool rows on every chain carry both token images.
  tokenLogos: defineTable({
    key: v.string(),            // `${chainId}:${lowercase address}`
    logoURI: v.string(),        // "" = looked up, no logo; retried after a week
    updatedAt: v.float64(),
  }).index("by_key", ["key"]),


  // ── Shared server-computed caches ─────────────────────────────────────────
  // Two generic stores replace the "one bespoke table per dataset" pattern
  // (discoverPools/marketSnapshots above predate them and are left in place).


  // On-demand memo cache for data keyed by user input (a pool address, a token
  // pair) — too many combinations to precompute, but identical across everyone
  // who asks for the same key. Filled lazily by convex/cacheFill.ts and read
  // straight from the table on every later hit until `expiresAt`.
  // Contract ABIs for the MCP connector (convex/abis.ts): one row per chain + address, kept until expiresAt.
  // Public REST API (convex/apiGate.ts): keys, stored as SHA-256 hashes, and per-minute call counters.
  apiKeys: defineTable({
    hash: v.string(),
    prefix: v.string(),       // first characters of the key, shown to its owner and used by support
    name: v.string(),
    contact: v.optional(v.string()),
    tier: v.union(v.literal("free"), v.literal("partner")),
    calls: v.float64(),
    createdAt: v.float64(),
    lastUsedAt: v.optional(v.float64()),
    createdIp: v.string(),
    disabled: v.boolean(),
  }).index("by_hash", ["hash"]).index("by_prefix", ["prefix"]),

  apiRate: defineTable({
    bucket: v.string(),       // "key:<hash>", "ip:<address>" or "mk:<ip>:<day>" for key creation
    windowStart: v.float64(),
    count: v.float64(),
  }).index("by_bucket", ["bucket"]).index("by_window", ["windowStart"]),

  abis: defineTable({
    key: v.string(),          // "<chainId>:<address lowercase>"
    json: v.string(),         // ResolvedAbi (src/lib/abi/resolve.ts)
    source: v.string(),       // "sourcify" | "bytecode"
    updatedAt: v.float64(),
    expiresAt: v.float64(),
  }).index("by_key", ["key"]),

  cacheEntries: defineTable({
    key: v.string(),
    json: v.string(),
    updatedAt: v.float64(),
    expiresAt: v.float64(),
  }).index("by_key", ["key"])
    .index("by_expires", ["expiresAt"]),

  // Prices refreshed every 5 min via cron
  tokenPrices: defineTable({
    address: v.string(),
    priceUsd: v.float64(),
    liquidityUsd: v.float64(),
    updatedAt: v.float64(),
  }).index("by_address", ["address"]),

  // ── User profiles ─────────────────────────────────────────────────────────

  users: defineTable({
    walletAddress: v.string(),         // lowercase — primary key
    joinedAt: v.float64(),             // ms timestamp when first connected
    lastCheckIn: v.optional(v.float64()),
    lastWeeklyClaim: v.optional(v.float64()), // ms timestamp of last weekly bonus
    currentStreak: v.float64(),        // consecutive daily check-ins
    longestStreak: v.float64(),
    totalCheckIns: v.float64(),
    points: v.float64(),               // XP — convertible to BTB later
    // BTB held at the last check-in, read on-chain. The holder bonus counts
    // the lower of this and today's balance, so BTB has to stay put from one
    // check-in to the next to earn: passing it wallet to wallet pays once.
    btbAtCheckIn: v.optional(v.float64()),
    portfolioValueUsd: v.optional(v.float64()),
    portfolioUpdatedAt: v.optional(v.float64()),
    // Who invited this wallet (lowercase), set once with the wallet's own signed session. The inviter earns a share
    // of every point this wallet earns (REFERRAL_SHARE); referralXp is what a wallet has earned that way in total.
    referredBy: v.optional(v.string()),
    referralXp: v.optional(v.float64()),
  }).index("by_wallet", ["walletAddress"]).index("by_referrer", ["referredBy"]),

  // Quest proof submissions (tweets, articles, installs…). XP is only credited
  // on approval — nothing here awards points at submission time, because none
  // of these proofs can be verified by the server.
  questSubmissions: defineTable({
    walletAddress: v.string(),         // lowercase
    questId: v.string(),               // key into convex/questCatalog.ts
    proof: v.string(),                 // link, handle, or free text per quest.proof
    xp: v.float64(),                   // snapshotted from the catalog at submit time
    status: v.string(),                // "pending" | "approved" | "rejected"
    submittedAt: v.float64(),
    reviewedAt: v.optional(v.float64()),
    reviewNote: v.optional(v.string()),
    awardedEpochId: v.optional(v.float64()),
  }).index("by_wallet", ["walletAddress"])
    .index("by_wallet_quest", ["walletAddress", "questId"])
    .index("by_status", ["status", "submittedAt"]),

  // Once-a-day XP awards (Simulate: first pool checked, cross-chain research
  // per chain). `day` is UTC midnight ms; `key` names the action so a second
  // hit the same day is a no-op instead of a second payout.
  dailyAwards: defineTable({
    walletAddress: v.string(),         // lowercase
    day: v.float64(),
    key: v.string(),                   // "simulate:pool" | "simulate:chain:<chainId>"
    xp: v.float64(),
    createdAt: v.float64(),
  }).index("by_wallet_day_key", ["walletAddress", "day", "key"]),

  // What each check-in came from, for spotting one person with many wallets (convex/sybil.ts). Hashes only: the IP
  // and its network are salted SHA-256, the device id is random per browser, the fingerprint is a hash of browser traits.
  checkInSignals: defineTable({
    walletAddress: v.string(),         // lowercase
    epochId: v.float64(),
    day: v.float64(),                  // unix day
    at: v.float64(),
    ipHash: v.optional(v.string()),
    netHash: v.optional(v.string()),   // the IPv4 /24 or IPv6 /48 it came from
    deviceId: v.optional(v.string()),
    fpHash: v.optional(v.string()),
  }).index("by_epoch", ["epochId"])
    .index("by_wallet_day", ["walletAddress", "day"])
    .index("by_day", ["day"]),

  // Per-epoch XP ledger. `users.points` stays a lifetime vanity counter; the
  // weekly BTB split is decided purely by what a wallet earned inside one
  // Friday→Friday window, so every award site writes here too.
  epochPoints: defineTable({
    epochId: v.float64(),
    walletAddress: v.string(),         // lowercase
    points: v.float64(),
    // Why this wallet keeps its full share this week even inside a multi-wallet cluster (convex/sybil.ts):
    // "rebalance" (the agent rebalanced its position) or "holds BTB" (it earned the holding bonus).
    fullShare: v.optional(v.string()),
    updatedAt: v.float64(),
  }).index("by_epoch_wallet", ["epochId", "walletAddress"])
    .index("by_epoch", ["epochId"])
    .index("by_wallet", ["walletAddress"]),

  // One row per weekly reward epoch. Created lazily when the first user
  // requests a payout, closed by the Friday cron.
  rewardEpochs: defineTable({
    epochId: v.float64(),
    state: v.string(),                 // "open" | "burning" | "paying" | "paid" | "failed"
    startsAt: v.float64(),
    endsAt: v.float64(),
    carryInRaw: v.string(),            // BTB wei rolled over from the previous epoch
    oposBurnedRaw: v.optional(v.string()),
    btbPotRaw: v.optional(v.string()), // burn proceeds + carry-in — the whole pot
    carryOutRaw: v.optional(v.string()), // pro-rata remainder, rolls into next epoch
    totalPoints: v.optional(v.float64()),
    requesterCount: v.optional(v.float64()),
    burnTxHash: v.optional(v.string()),
    settledAt: v.optional(v.float64()),
    error: v.optional(v.string()),
  }).index("by_epoch", ["epochId"])
    .index("by_state", ["state"]),

  // A wallet's opt-in to one epoch's split. The by_epoch_wallet index is what
  // enforces "one request per user per week" — insertion checks it first.
  rewardRequests: defineTable({
    epochId: v.float64(),
    walletAddress: v.string(),         // lowercase
    pointsAtRequest: v.float64(),      // informational; settlement re-reads epochPoints
    requestedAt: v.float64(),
    pointsAtSettle: v.optional(v.float64()),
    awardedRaw: v.optional(v.string()),
    // XP the split counted after the multi-wallet and real-wallet rules (convex/sybil.ts), and why it differs.
    pointsCounted: v.optional(v.float64()),
    note: v.optional(v.string()),
  }).index("by_epoch_wallet", ["epochId", "walletAddress"])
    .index("by_epoch", ["epochId"])
    .index("by_wallet", ["walletAddress"]),

  // Retired with the vote page (2026-10-24): nothing reads or writes it. Kept so the deploy does not trip on the rows
  // already stored; clear it in the Convex dashboard, then delete this entry.
  aeroVotePools: defineTable({
    chainId: v.float64(),
    pools: v.string(),
    aeroUsd: v.float64(),
    updatedAt: v.float64(),
  }).index("by_chain", ["chainId"]),

  // The $1 LP rule's last answer per wallet (convex/lpGate.ts), so check-in and Simulate do not re-read every time.
  lpGateCache: defineTable({
    walletAddress: v.string(),       // lowercase
    ok: v.boolean(),
    usd: v.float64(),
    checkedAt: v.float64(),
  }).index("by_wallet", ["walletAddress"]),

  // Public RPCs per chain, tested and ranked by convex/rpcHealth.ts (from chainlist.org plus our own list). The app
  // and the agent read from these first; the hardcoded lists in src/lib are only the backup.
  rpcEndpoints: defineTable({
    chainId: v.float64(),
    endpoints: v.array(v.object({
      url: v.string(),
      latencyMs: v.float64(),
      archive: v.boolean(),      // answers reads about 5,000 blocks back
      logRange: v.float64(),     // largest eth_getLogs block range accepted (10000, 2000, 500 or 0)
      cors: v.boolean(),         // a web page may call it
      tracking: v.string(),      // chainlist's privacy label: none | limited | yes | unknown
    })),
    tested: v.float64(),
    checkedAt: v.float64(),
  }).index("by_chain", ["chainId"]),

  // Durable BTB payout queue. Rows are only ever created by settlement, never
  // by a client, and the worker sends at most one transfer at a time so the
  // treasury EOA never races its own nonce.
  rewardPayouts: defineTable({
    epochId: v.float64(),
    walletAddress: v.string(),         // lowercase
    amountRaw: v.string(),             // BTB wei
    // "claimable" — settled and waiting for the user to press Claim. Expires
    // into "expired" when the next epoch settles; its BTB rejoins the pot.
    // "alerts" — moved into the wallet's alert balance instead of sent; the
    // BTB stays in the treasury and joins the next pot like an expired share.
    state: v.string(),                 // "claimable" | "queued" | "sending" | "submitted" | "confirmed" | "failed" | "expired" | "alerts"
    attempts: v.float64(),
    createdAt: v.float64(),
    updatedAt: v.float64(),
    nextAttemptAt: v.optional(v.float64()),
    leaseUntil: v.optional(v.float64()),
    workerId: v.optional(v.string()),
    txHash: v.optional(v.string()),
    error: v.optional(v.string()),
  }).index("by_state_created", ["state", "createdAt"])
    .index("by_epoch", ["epochId"])
    .index("by_wallet", ["walletAddress"]),


  // Latest token balance snapshot per user (upserted on each portfolio refresh)
  userTokenBalances: defineTable({
    walletAddress: v.string(),
    tokenAddress: v.string(),
    symbol: v.string(),
    name: v.string(),
    decimals: v.float64(),
    logoURI: v.optional(v.string()),
    balanceFormatted: v.string(),
    balanceRaw: v.string(),
    valueUsd: v.float64(),
    updatedAt: v.float64(),
  }).index("by_wallet", ["walletAddress"])
    .index("by_wallet_token", ["walletAddress", "tokenAddress"]),




  // Measured ±5% range APR per chain (convex/rangeYield.ts): open fee bands in
  // storage, latest measurement per pool as JSON.
  rangeYield: defineTable({
    chainId: v.float64(),
    bandsFile: v.id("_storage"),
    yields: v.string(),
    lpShares: v.optional(v.string()), // { poolId: share of swap fees LPs keep, 0..1 }
    updatedAt: v.float64(),
  }).index("by_chain", ["chainId"]),

  // Smart LPs per chain (convex/smartLps.ts): tracked positions in storage,
  // each pool's ranking as JSON.
  smartLps: defineTable({
    chainId: v.float64(),
    stateFile: v.id("_storage"),
    results: v.string(),
    updatedAt: v.float64(),
  }).index("by_chain", ["chainId"]),

  // ── Shared pool-fact cache (server-written only) ───────────────────────────
  // Enrichment results (fee tier, AMM class, ±5% range APR) probed by the
  // server route. Clients READ these but can never write them — writes carry a
  // secret checked against the POOL_FACTS_SECRET Convex env var, so one user
  // cannot poison another user's view.
  poolFacts: defineTable({
    chainId: v.float64(),
    address: v.string(),       // lowercase pool address
    feePct: v.optional(v.float64()),   // fraction (0.0005 = 0.05%)
    ammClass: v.string(),      // 'v3' | 'v2' | 'algebra' | 'unknown'
    rangeApr: v.optional(v.float64()), // ±5% range APR % when priceable
    updatedAt: v.float64(),
    expiresAt: v.float64(),
  }).index("by_chain_address", ["chainId", "address"]),
});
