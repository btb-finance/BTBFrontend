/**
 * Auto management moved to the Rust API (api-rs/src/autolp.rs) and Postgres. This file is the bridge, on once
 * AUTO_LP_MOVED is set in the Convex environment:
 *  - Convex stops checking and moving positions (autoRebalance.ts, autoRebalanceActions.ts ask autoMoved()).
 *  - Rust answers for the jobs; `mirror` keeps the copy here, which the panel on btb.finance reads.
 *  - `apply` does what still lives here: the BTB balance, the owner's inbox, position tags and XP. Once per `ref`.
 *  - `forward` passes on what an owner changes on btb.finance.
 * Everything Rust calls needs CONVEX_EXPORT_SECRET, the same secret on both sides.
 */
import { v } from "convex/values";
import { internal } from "./_generated/api";
import type { Id } from "./_generated/dataModel";
import { internalAction, mutation, query, type MutationCtx } from "./_generated/server";
import { addEpochPoints } from "./rewards";
import { apiUrl, moved } from "./rewardsExport";
import { availableFor, balanceMoved, creditRow, spendCredit } from "./credit";
import { carryTags, freeLeft, payAction } from "./autoRebalance";
import { REBALANCE_XP } from "./xpRules";

export const autoMoved = () => !!process.env.AUTO_LP_MOVED;

function check(secret: string) {
  const want = process.env.CONVEX_EXPORT_SECRET ?? "";
  if (want.length < 16 || secret !== want) throw new Error("forbidden");
}

/** For the imports: whether Convex has stopped, and until when a transaction of its may still be on its way. */
export const state = query({
  args: { secret: v.string() },
  handler: async (ctx, { secret }) => {
    check(secret);
    const locks = await ctx.db.query("rebalanceLocks").collect();
    return { moved: autoMoved(), rewardsMoved: moved(), busyUntil: Math.max(0, ...locks.map((l) => l.until)) };
  },
});

export const account = query({
  args: { secret: v.string(), address: v.string() },
  handler: async (ctx, { secret, address }) => {
    check(secret);
    // Rust asks again after its import instead of acting on a balance that no longer counts.
    if (balanceMoved()) throw new Error("the balances have moved");
    return { freeLeft: await freeLeft(ctx, address), total: (await availableFor(ctx, address)).total };
  },
});

/** Everything the balance import in Rust needs, in one query so it is all from the same moment. */
export const balances = query({
  args: { secret: v.string() },
  handler: async (ctx, { secret }) => {
    check(secret);
    const [credits, trials, deposits, payments, charges] = await Promise.all([
      ctx.db.query("alertCredits").collect(), ctx.db.query("autoTrials").collect(), ctx.db.query("alertDeposits").collect(),
      ctx.db.query("topUpPayments").collect(), ctx.db.query("autoCharges").collect(),
    ]);
    return { moved: balanceMoved(), credits, trials, deposits, payments, charges };
  },
});

/** What the owners still have here besides that: the labels on their positions and 90 days of messages. Rust reads it once. */
export const leftovers = query({
  args: { secret: v.string() },
  handler: async (ctx, { secret }) => {
    check(secret);
    const since = Date.now() - 90 * 86_400_000;
    const [tags, events] = await Promise.all([
      ctx.db.query("positionTags").collect(),
      // The newest 8,000: an answer holds no longer list (there were 2,850 on 2026-12-26).
      ctx.db.query("alertEvents").withIndex("by_created", (q) => q.gte("createdAt", since)).order("desc").take(8_000),
    ]);
    return {
      tags: tags.map((t) => ({ address: t.address, key: t.key, tag: t.tag, updatedAt: t.updatedAt })),
      events: events.map((e) => ({ id: e._id, address: e.address, kind: e.kind, label: e.label, message: e.message, createdAt: e.createdAt, readAt: e.readAt })),
    };
  },
});

/** The copy of a balance that changed in Rust, for the panel on btb.finance. */
export const mirrorBalance = mutation({
  args: { secret: v.string(), address: v.string(), balance: v.float64(), used: v.float64() },
  handler: async (ctx, { secret, address, balance, used }) => {
    check(secret);
    if (!balanceMoved()) throw new Error("the balances have not moved");
    const row = await creditRow(ctx, address);
    if (row) await ctx.db.patch(row._id, { balance, updatedAt: Date.now() });
    else await ctx.db.insert("alertCredits", { address, balance, fast: false, updatedAt: Date.now() });
    const trial = await ctx.db.query("autoTrials").withIndex("by_address", (q) => q.eq("address", address)).unique();
    if (trial) await ctx.db.patch(trial._id, { used });
    else if (used > 0) await ctx.db.insert("autoTrials", { address, used });
  },
});

const orNull = <T extends ReturnType<typeof v.string> | ReturnType<typeof v.float64> | ReturnType<typeof v.boolean>>(x: T) => v.union(x, v.null());

export const mirror = mutation({
  args: {
    secret: v.string(), id: v.id("autoRebalances"),
    row: v.object({
      tokenId: v.string(), gauge: orNull(v.string()), intervalMin: v.float64(), active: v.boolean(), status: v.string(), note: orNull(v.string()),
      lastInRange: orNull(v.boolean()), lastCheckedAt: orNull(v.float64()), lastRebalancedAt: orNull(v.float64()), nextCheckAt: v.float64(),
      checks: v.float64(), rebalances: v.float64(), compound: v.boolean(), compounds: v.float64(), lastCompoundedAt: orNull(v.float64()),
      lastRewardClaimAt: orNull(v.float64()), pool: orNull(v.string()), spentBtb: v.float64(), failures: v.float64(),
      snapshot: orNull(v.string()), snapshotStaked: v.boolean(),
    }),
  },
  handler: async (ctx, { secret, id, row }) => {
    check(secret);
    if (!(await ctx.db.get(id))) return;
    // Null clears a field; Convex does that with undefined.
    await ctx.db.patch(id, { ...Object.fromEntries(Object.entries(row).map(([k, x]) => [k, x ?? undefined])), updatedAt: Date.now() });
  },
});

const message = v.object({ title: v.string(), message: v.string() });

async function tell(ctx: MutationCtx, address: string, label: string, e: { title: string; message: string }) {
  await ctx.db.insert("alertEvents", { address, kind: "auto", label, message: e.message, createdAt: Date.now() });
  await ctx.scheduler.runAfter(0, internal.pushActions.sendPush, { address, title: e.title, body: e.message, url: "/portfolio" });
}

export const apply = mutation({
  args: {
    secret: v.string(), ref: v.string(), id: v.id("autoRebalances"),
    charge: v.optional(v.object({ kind: v.union(v.literal("check"), v.literal("action")), cost: v.float64() })),
    event: v.optional(message), broke: v.optional(message),
    carry: v.optional(v.object({ from: v.string(), to: v.string() })), xp: v.optional(v.boolean()),
  },
  handler: async (ctx, a): Promise<{ paid: boolean; btb: number }> => {
    check(a.secret);
    const done = await ctx.db.query("autoCharges").withIndex("by_ref", (q) => q.eq("ref", a.ref)).unique();
    if (done) return { paid: done.paid, btb: done.btb };
    // Never "not paid" for a balance that moved: Rust keeps the charge and takes it itself after its import.
    if (a.charge && balanceMoved()) throw new Error("the balances have moved");
    const row = await ctx.db.get(a.id);
    if (!row) return { paid: true, btb: 0 };
    let r = { paid: true, btb: 0 };
    if (a.charge?.kind === "action") r = await payAction(ctx, row.address, a.charge.cost);
    // Checks are free while the owner still has free actions to try it with.
    else if (a.charge && (await freeLeft(ctx, row.address)) === 0) {
      const paid = await spendCredit(ctx, row.address, a.charge.cost);
      r = { paid, btb: paid ? a.charge.cost : 0 };
    }
    await ctx.db.insert("autoCharges", { ref: a.ref, address: row.address, ...r, createdAt: Date.now() });
    if (a.carry) await carryTags(ctx, row.address, row.chainId, a.carry.from, a.carry.to);
    if (a.event) {
      const left = await freeLeft(ctx, row.address);
      const text = a.charge?.kind !== "action" ? ""
        : r.btb > 0 ? `${r.btb.toLocaleString("en-US")} BTB used.`
        : r.paid ? `Free (${left} free action${left === 1 ? "" : "s"} left).` : "Your BTB balance ran out. Top up to resume.";
      await tell(ctx, row.address, row.label, { title: a.event.title, message: a.event.message.replace("{paid}", text) });
    }
    if (!r.paid && a.broke) await tell(ctx, row.address, row.label, a.broke);
    if (a.xp) {
      const user = await ctx.db.query("users").withIndex("by_wallet", (q) => q.eq("walletAddress", row.address)).unique();
      if (user) {
        await ctx.db.patch(user._id, { points: user.points + REBALANCE_XP });
        await addEpochPoints(ctx, row.address, REBALANCE_XP, false, `Agent rebalanced ${row.label}`, "rebalance");
      }
    }
    return r;
  },
});

/** Passes an owner's change to Rust, tried again for a while when it does not answer. `at` keeps late ones in order. */
export const forward = internalAction({
  args: { command: v.any(), attempt: v.optional(v.float64()) },
  handler: async (ctx, { command, attempt }) => {
    const n = attempt ?? 0;
    const again = (why: string) => {
      if (n >= 12) throw new Error(`auto management change was not delivered: ${why}`);
      return ctx.scheduler.runAfter(Math.min(2_000 * 2 ** n, 600_000), internal.autoMove.forward, { command, attempt: n + 1 });
    };
    try {
      const res = await fetch(`${apiUrl()}/api/v1/admin/auto-manage/command`, {
        method: "POST",
        headers: { "content-type": "application/json", "x-btb-forward": process.env.CONVEX_EXPORT_SECRET ?? "" },
        body: JSON.stringify(command),
        signal: AbortSignal.timeout(15_000),
      });
      if (!res.ok) await again(`${res.status}`);
    } catch (e) { await again((e as Error).message); }
  },
});

/** Called where a job changes here: nothing before the move, a forward after it. */
export async function passOn(ctx: MutationCtx, command: { kind: "start"; id: Id<"autoRebalances"> } | { kind: "change"; id: Id<"autoRebalances">; change: Record<string, unknown> } | { kind: "wake"; address: string }) {
  if (!autoMoved()) return;
  const row = command.kind === "start" ? await ctx.db.get(command.id) : undefined;
  await ctx.scheduler.runAfter(0, internal.autoMove.forward, { command: { ...command, at: Date.now(), ...(row ? { row } : {}) } });
}
