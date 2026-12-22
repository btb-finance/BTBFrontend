/**
 * Weekly rewards moved to the Rust API (api-rs/src/rewards.rs) and Postgres. This file is the bridge:
 *  - `page`: a read-only export of the rewards tables (and the auto management jobs, convex/autoMove.ts), only with CONVEX_EXPORT_SECRET (the same secret is set on Flux).
 *    The Rust import pages through it once, at the move.
 *  - `moved()`: true once REWARDS_MOVED is set in the Convex environment. From then on Convex stops closing weeks and
 *    sending payouts, and forwards to Rust the XP it still awards and the old site's check-ins.
 */
import { v } from "convex/values";
import { internalAction, query } from "./_generated/server";

export const moved = () => !!process.env.REWARDS_MOVED;
export const apiUrl = () => (process.env.BTB_API_URL || "https://mcp.btb.finance").replace(/\/$/, "");

const TABLES = ["users", "epochPoints", "checkInSignals", "rewardEpochs", "rewardRequests", "rewardPayouts", "dailyAwards", "autoRebalances"] as const;

export const page = query({
  args: { secret: v.string(), table: v.string(), cursor: v.union(v.string(), v.null()) },
  handler: async (ctx, { secret, table, cursor }) => {
    const want = process.env.CONVEX_EXPORT_SECRET ?? "";
    if (want.length < 16 || secret !== want) throw new Error("forbidden");
    if (!(TABLES as readonly string[]).includes(table)) throw new Error("unknown table");
    return ctx.db.query(table as (typeof TABLES)[number]).paginate({ cursor, numItems: 1000 });
  },
});

/** XP awarded in Convex after the move, sent to Rust. `key` makes a retry harmless. */
export const forward = internalAction({
  args: { walletAddress: v.string(), xp: v.float64(), reason: v.optional(v.string()), fullShare: v.optional(v.string()), key: v.string() },
  handler: async (_ctx, a) => {
    const res = await fetch(`${apiUrl()}/api/v1/admin/rewards/award`, {
      method: "POST",
      headers: { "content-type": "application/json", "x-btb-forward": process.env.CONVEX_EXPORT_SECRET ?? "" },
      body: JSON.stringify(a),
      signal: AbortSignal.timeout(20_000),
    });
    if (!res.ok) throw new Error(`forward failed: ${res.status}`);
  },
});
