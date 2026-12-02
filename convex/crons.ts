import { cronJobs } from "convex/server";
import { internal } from "./_generated/api";
import { BATCH_CHECKS } from "./autoRebalanceConfig";

const crons = cronJobs();

// Crons run on EVERY deployment they're pushed to — including dev, 24/7,
// which double-bills all the background refreshes. Dev has DISABLE_CRONS=1
// set (`npx convex env set DISABLE_CRONS 1`); prod leaves it unset.
if (process.env.DISABLE_CRONS !== "1") {
  // Ethereum token list from the public DEX lists. They change slowly and the
  // refresh only writes what changed, so once a week is plenty.
  crons.weekly("refresh token list", { dayOfWeek: "monday", hourUTC: 3, minuteUTC: 0 }, internal.tokens.fetchTokenLists);

  // Refresh USD prices via DexScreener. Every 15 minutes: quotes and balances never come from this table, and the
  // free plan's function and compute limits are shared with everything else here.
  crons.interval("refresh token prices", { minutes: 15 }, internal.prices.fetchPrices);

  // ── Shared 30-minute snapshots ──────────────────────────────────────────
  // Everything below is identical for every visitor, so it is computed once
  // per tick server-side and read from a single row in the browser. 30 minutes
  // is the standard staleness budget for shared data (see src/lib/cacheKeys.ts
  // for the matching client-side TTLs); anything that must be fresher —
  // prices, quotes, receipts, per-wallet balances — is deliberately not here.

  // Precompute the Discover pool list — the frontend reads the snapshot
  // instead of running the slow multi-API pipeline per visitor. One run is a
  // ~26 minute chain of paid action steps (base pass, one DEX coverage pass per
  // chain, logos, Merkl) and was most of the action compute bill at every 30
  // minutes. Pool stats are mostly 24h figures, so every 6 hours is plenty;
  // balances, positions, prices and quotes never come from this snapshot.
  // Moved to BTB's Rust API (api-rs/src/poolsync.rs, rangeyield.rs) on 2026-12-02:
  // crons.interval("refresh discover pools", { hours: 6 }, internal.discoverRefresh.refresh);


  // Measured ±5% range APR (convex/rangeYieldActions.ts): what a ±5% band on each Discover pool really earned, read
  // from the pools' own fee counters. One band opens per pool per day, so this runs daily.
  // Moved to BTB's Rust API (api-rs/src/poolsync.rs, rangeyield.rs) on 2026-12-02:
  // crons.daily("measure range yields", { hourUTC: 2, minuteUTC: 40 }, internal.rangeYieldActions.refresh);

  // Smart LPs (convex/smartLpsActions.ts): positions in the busiest pools that stayed in range and beat holding.
  crons.daily("rank smart LPs", { hourUTC: 3, minuteUTC: 20 }, internal.smartLpsActions.refresh);

  // Aero allocator (convex/aeroAllocator.ts): every Base gauge with what it pays. The fee pace is read from the last hour of
  // fee releases on top of a stored record, so an hourly run is a few dozen calls.
  crons.interval("refresh aero allocator", { hours: 1 }, internal.aeroAllocator.refresh, {});

  // Drop expired memo-cache rows (simulator pool/token lookups) so the table
  // stays bounded — the sweep is batched, so it runs often.
  crons.interval("purge expired cache", { minutes: 30 }, internal.cacheFill.purge);

  // Range alerts for LP positions of wallets holding 10,000 BTB or more. Each
  // tick reads only what is due: free alerts hourly, paid fast ones every tick.
  crons.interval("check LP range alerts", { minutes: 5 }, internal.alertsActions.check);

  // Auto-rebalance schedules each position's next check itself; this only
  // picks up a row whose scheduled check was lost (a restart), so it is cheap.
  crons.interval("sweep auto-rebalance schedules", { minutes: 30 }, internal.autoRebalance.sweep);

  // Test every public RPC (chainlist.org plus our own lists) for each chain and keep the best, ranked (convex/rpcHealth.ts).
  crons.interval("refresh tested RPC lists", { hours: 6 }, internal.rpcHealth.refreshAll);

  // Daily cleanup (convex/cleanup.ts): notifications older than 90 days, chat beyond 200 messages a wallet, expired
  // sign-ins, and everything about wallets with no check-in and no XP for 90 days.
  crons.daily("daily cleanup", { hourUTC: 4, minuteUTC: 17 }, internal.cleanup.daily);

  // Batched auto-rebalance checks (convex/autoRebalanceBatch.ts). Registered only when live: in shadow mode it only
  // compared answers, reading every auto-rebalance row and writing a log row 1,440 times a day, which is what took the
  // deployment over the free plan (2026-11-17). The per-position checks do the real work either way.
  if (BATCH_CHECKS === "live") {
    crons.interval("batched auto-rebalance checks", { minutes: 1 }, internal.autoRebalanceBatch.sweepChecks);
  }

  // Settle the weekly rewards epoch: unwrap the OPOS tax the treasury collected
  // into BTB and queue a pro-rata payout per requester. Epochs end Friday 00:00
  // UTC; this ticks hourly rather than weekly so a failed settlement retries an
  // hour later instead of waiting a full week.
  crons.interval("close due rewards epoch", { hours: 1 }, internal.rewards.closeEpoch);

  // Safety net for the payout queue — the worker chains itself, but a Convex
  // restart mid-drain would otherwise leave leased rows waiting for next Friday.
  // A claim starts the drain itself, so this is only the backup: hourly is enough.
  crons.interval("drain reward payouts", { hours: 1 }, internal.rewardsActions.drain);

  // REST API rate-limit windows older than two days.
  crons.daily("sweep api rate windows", { hourUTC: 4, minuteUTC: 30 }, internal.apiGate.sweep);
}

export default crons;
