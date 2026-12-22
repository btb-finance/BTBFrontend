import { query, mutation, internalMutation, internalQuery, type MutationCtx, type QueryCtx } from "./_generated/server";
import { internal } from "./_generated/api";
import { v } from "convex/values";
import type { Doc, Id } from "./_generated/dataModel";
import { availableFor, spendCredit } from "./credit";
import { addEpochPoints } from "./rewards";
import { REBALANCE_XP } from "./xpRules";
import { sessionWallet } from "./sessions";
import { autoMoved, passOn } from "./autoMove";
import { AUTO_CHAIN_NAMES, BATCH_CHECKS, CHECK_INTERVALS, CHECK_BTB, FREE_ACTIONS, isFarmManager, rebalanceBtb, unpackPosition } from "./autoRebalanceConfig";

/** Free-trial rebalances and compounds the owner has left. */
export async function freeLeft(ctx: QueryCtx | MutationCtx, address: string): Promise<number> {
  const row = await ctx.db.query("autoTrials").withIndex("by_address", (q) => q.eq("address", address.toLowerCase())).unique();
  return Math.max(0, FREE_ACTIONS - (row?.used ?? 0));
}

/**
 * The owner's auto-rebalance state in plain lines, for the BTB Agent: every
 * position it looks after (from the last check's snapshot), what it has done
 * and cost, and the free actions left.
 */
export async function autoSummaryFor(ctx: QueryCtx, address: string): Promise<{ freeActions: number; lines: string[] }> {
  const a = address.toLowerCase();
  const rows = (await ctx.db.query("autoRebalances").withIndex("by_address", (q) => q.eq("address", a)).collect()).filter((r) => r.status !== "stopped");
  const lines = rows.map((r) => {
    let amounts = "";
    try {
      if (r.snapshot) {
        const p = unpackPosition<{ id: bigint; symbol0: string; symbol1: string; amount0: bigint; amount1: bigint; decimals0: number; decimals1: number; inRange: boolean; fee: number }>(r.snapshot);
        if (p.id.toString() === r.tokenId) {
          const f = (v: bigint, d: number) => Number((Number(v) / 10 ** d).toPrecision(5));
          amounts = `, holds ${f(p.amount0, p.decimals0)} ${p.symbol0} + ${f(p.amount1, p.decimals1)} ${p.symbol1}, ${p.inRange ? "in range" : "out of range"} at the last check`;
        }
      }
    } catch { /* no snapshot detail */ }
    const staking = !r.gauge ? "not staked" : isFarmManager(r.chainId, r.positionManager) ? "staked in Giga's farm for GIGA" : "staked in its gauge";
    const ago = (t?: number) => (t ? `${Math.max(1, Math.round((Date.now() - t) / 60_000))} min ago` : "never");
    return `${r.label} (position #${r.tokenId}, ${AUTO_CHAIN_NAMES[r.chainId] ?? r.chainId}, ${staking}): ${r.active ? "active" : "paused"}, status ${r.status}${r.note ? ` (${r.note})` : ""}, checked every ${r.intervalMin} min, last check ${ago(r.lastCheckedAt)}, ${r.rebalances} rebalance${r.rebalances === 1 ? "" : "s"}${r.rebalances ? ` (last ${ago(r.lastRebalancedAt)})` : ""}, ${r.compounds ?? 0} compound${r.compounds === 1 ? "" : "s"}, auto-compound ${r.compound ? "on" : "off"}, ${r.spentBtb} BTB spent so far${amounts}.`;
  });
  return { freeActions: await freeLeft(ctx, a), lines };
}

/** Use one free action if any are left. */
async function useFree(ctx: MutationCtx, address: string): Promise<boolean> {
  const a = address.toLowerCase();
  const row = await ctx.db.query("autoTrials").withIndex("by_address", (q) => q.eq("address", a)).unique();
  if ((row?.used ?? 0) >= FREE_ACTIONS) return false;
  if (row) await ctx.db.patch(row._id, { used: row.used + 1 });
  else await ctx.db.insert("autoTrials", { address: a, used: 1 });
  return true;
}

/** Pay for a rebalance or compound: a free action first, then BTB. */
export async function payAction(ctx: MutationCtx, address: string, cost: number): Promise<{ paid: boolean; btb: number }> {
  if (await useFree(ctx, address)) return { paid: true, btb: 0 };
  return (await spendCredit(ctx, address, cost)) ? { paid: true, btb: cost } : { paid: false, btb: 0 };
}

/**
 * Auto-rebalance bookkeeping. A row is one position the owner moved into their
 * V6 wallet. Each row's next check is scheduled on its own (no polling), and
 * every reschedule bumps `gen` so an older scheduled check for the row does
 * nothing. Checks and rebalances are charged from the BTB balance only after
 * they succeed.
 */

const validInterval = (min: number) => (CHECK_INTERVALS as readonly number[]).includes(min);

/**
 * Run the check for this generation at `at`. In live batch mode nothing is scheduled per row: the minute sweep picks
 * the row up once `nextCheckAt` passes (convex/autoRebalanceBatch.ts).
 */
async function timer(ctx: MutationCtx, id: Id<"autoRebalances">, at: number, gen: number, retry?: boolean) {
  if (BATCH_CHECKS === 'live' || autoMoved()) return;
  await ctx.scheduler.runAt(at, internal.autoRebalanceActions.check, { id, gen, retry });
}

/** Point the row at its next check and schedule it; any earlier schedule becomes a no-op. */
async function schedule(ctx: MutationCtx, row: Doc<"autoRebalances">, at: number, patch: Partial<Doc<"autoRebalances">> = {}) {
  const gen = row.gen + 1;
  await ctx.db.patch(row._id, { ...patch, nextCheckAt: at, gen, retryNext: false, updatedAt: Date.now() });
  await timer(ctx, row._id, at, gen);
}

/**
 * BTB just arrived for this owner: check every job waiting on the balance ("short") in a few seconds, instead of at
 * its next scheduled check, which on a daily interval was up to a day after the top-up.
 */
export const wakeShort = internalMutation({
  args: { address: v.string() },
  handler: async (ctx, { address }) => {
    if (autoMoved()) return passOn(ctx, { kind: "wake", address: address.toLowerCase() });
    const rows = await ctx.db.query("autoRebalances").withIndex("by_address", (q) => q.eq("address", address.toLowerCase())).collect();
    for (const row of rows) if (row.active && row.status === "short") await schedule(ctx, row, Date.now() + 5_000);
  },
});

async function ownedRow(ctx: MutationCtx, sessionToken: string, id: Id<"autoRebalances">) {
  const wallet = await sessionWallet(ctx, sessionToken);
  if (!wallet) return { error: "Your sign-in expired. Sign in again." } as const;
  const row = await ctx.db.get(id);
  if (!row || row.address !== wallet) return { error: "Not found." } as const;
  return { row } as const;
}

// ── Reads for the app ───────────────────────────────────────────────────────

export const listForAddress = query({
  args: { address: v.string() },
  handler: async (ctx, { address }) => {
    const a = address.toLowerCase();
    const rows = await ctx.db.query("autoRebalances").withIndex("by_address", (q) => q.eq("address", a)).collect();
    const { total } = await availableFor(ctx, a);
    return {
      balance: total,
      freeActions: await freeLeft(ctx, a),
      jobs: rows.filter((r) => r.status !== "stopped").map((r) => ({
        id: r._id, chainId: r.chainId, wallet: r.wallet, positionManager: r.positionManager, tokenId: r.tokenId,
        label: r.label, gauge: r.gauge ?? null, intervalMin: r.intervalMin, active: r.active, status: r.status,
        note: r.note ?? null, lastInRange: r.lastInRange ?? null, lastCheckedAt: r.lastCheckedAt ?? null,
        lastRebalancedAt: r.lastRebalancedAt ?? null, nextCheckAt: r.active ? r.nextCheckAt : null,
        checks: r.checks, rebalances: r.rebalances, spentBtb: r.spentBtb, rebalanceBtb: rebalanceBtb(r.chainId),
        compound: r.compound ?? false, compounds: r.compounds ?? 0, lastCompoundedAt: r.lastCompoundedAt ?? null,
        snapshot: r.snapshot ?? null, snapshotStaked: r.snapshotStaked ?? false,
      })),
    };
  },
});

// ── Owner controls (session-signed) ─────────────────────────────────────────

export const changeInterval = mutation({
  args: { sessionToken: v.string(), id: v.id("autoRebalances"), intervalMin: v.float64() },
  handler: async (ctx, a) => {
    if (!validInterval(a.intervalMin)) return { ok: false as const, reason: "Pick one of the listed intervals." };
    const r = await ownedRow(ctx, a.sessionToken, a.id);
    if ("error" in r) return { ok: false as const, reason: r.error };
    await passOn(ctx, { kind: "change", id: a.id, change: { intervalMin: a.intervalMin } });
    if (!r.row.active) { await ctx.db.patch(r.row._id, { intervalMin: a.intervalMin, updatedAt: Date.now() }); return { ok: true as const }; }
    const from = r.row.lastCheckedAt ?? Date.now();
    await schedule(ctx, r.row, Math.max(Date.now() + 5_000, from + a.intervalMin * 60_000), { intervalMin: a.intervalMin });
    return { ok: true as const };
  },
});

export const setActive = mutation({
  args: { sessionToken: v.string(), id: v.id("autoRebalances"), active: v.boolean() },
  handler: async (ctx, a) => {
    const r = await ownedRow(ctx, a.sessionToken, a.id);
    if ("error" in r) return { ok: false as const, reason: r.error };
    await passOn(ctx, { kind: "change", id: a.id, change: { active: a.active } });
    if (!a.active) {
      await ctx.db.patch(r.row._id, { active: false, status: "paused", note: undefined, gen: r.row.gen + 1, updatedAt: Date.now() });
      return { ok: true as const };
    }
    await schedule(ctx, r.row, Date.now() + 5_000, { active: true, status: "watching", note: undefined, failures: 0 });
    return { ok: true as const };
  },
});

/**
 * Keep the position staked in `gauge` across rebalances (the owner just staked
 * it from the wallet), or stop restaking it (null, after an unstake). The
 * adapter only ever stakes into the live gauge of the position's own pool, so
 * a wrong address here can only make a restake fail, never move anything.
 */
export const setGauge = mutation({
  args: { sessionToken: v.string(), id: v.id("autoRebalances"), gauge: v.union(v.string(), v.null()) },
  handler: async (ctx, a) => {
    if (a.gauge !== null && !/^0x[0-9a-fA-F]{40}$/.test(a.gauge)) return { ok: false as const, reason: "Invalid gauge." };
    const r = await ownedRow(ctx, a.sessionToken, a.id);
    if ("error" in r) return { ok: false as const, reason: r.error };
    await ctx.db.patch(r.row._id, { gauge: a.gauge?.toLowerCase() ?? undefined, updatedAt: Date.now() });
    await passOn(ctx, { kind: "change", id: a.id, change: { gauge: a.gauge } });
    return { ok: true as const };
  },
});

/** Turn auto-compound on or off for a position. */
export const setCompound = mutation({
  args: { sessionToken: v.string(), id: v.id("autoRebalances"), on: v.boolean() },
  handler: async (ctx, a) => {
    const r = await ownedRow(ctx, a.sessionToken, a.id);
    if ("error" in r) return { ok: false as const, reason: r.error };
    await ctx.db.patch(r.row._id, { compound: a.on, updatedAt: Date.now() });
    await passOn(ctx, { kind: "change", id: a.id, change: { compound: a.on } });
    return { ok: true as const };
  },
});

/** A compound landed on-chain: charge for it. */
/**
 * The checker found the position staked (or back in the wallet) on chain and records it. Used when the page could
 * not report the stake itself, as with a Safe whose co-owners sign later. Only called after an on-chain check.
 */
export const learnGauge = internalMutation({
  args: { id: v.id("autoRebalances"), gauge: v.union(v.string(), v.null()) },
  handler: async (ctx, a) => {
    const row = await ctx.db.get(a.id);
    if (!row) return;
    await ctx.db.patch(a.id, { gauge: a.gauge?.toLowerCase() ?? undefined, updatedAt: Date.now() });
  },
});

/** Alandale: the agent is about to look for signed LUTE rewards; spaces the next look by REWARD_CLAIM_EVERY_MS. */
export const markRewardClaim = internalMutation({
  args: { id: v.id("autoRebalances") },
  handler: async (ctx, { id }) => {
    const row = await ctx.db.get(id);
    if (row) await ctx.db.patch(row._id, { lastRewardClaimAt: Date.now() });
  },
});

export const recordCompound = internalMutation({
  args: { id: v.id("autoRebalances") },
  handler: async (ctx, { id }) => {
    const row = await ctx.db.get(id);
    if (!row) return null;
    const { paid, btb } = await payAction(ctx, row.address, rebalanceBtb(row.chainId));
    await ctx.db.patch(row._id, {
      lastCompoundedAt: Date.now(), compounds: (row.compounds ?? 0) + 1,
      spentBtb: row.spentBtb + btb, updatedAt: Date.now(),
      ...(paid ? {} : { active: false, status: "paused", note: "Your BTB balance ran out. Top up to resume.", gen: row.gen + 1 }),
    });
    return { btb, freeLeft: await freeLeft(ctx, row.address) };
  },
});

/** The owner took the position out of the wallet: stop for good. */
export const stop = mutation({
  args: { sessionToken: v.string(), id: v.id("autoRebalances") },
  handler: async (ctx, a) => {
    const r = await ownedRow(ctx, a.sessionToken, a.id);
    if ("error" in r) return { ok: false as const, reason: r.error };
    await ctx.db.patch(r.row._id, { active: false, status: "stopped", gen: r.row.gen + 1, updatedAt: Date.now() });
    await passOn(ctx, { kind: "change", id: a.id, change: { stop: true } });
    return { ok: true as const };
  },
});

// ── Written by the verified enable action ───────────────────────────────────

export const upsertVerified = internalMutation({
  args: {
    address: v.string(), wallet: v.string(), chainId: v.float64(), positionManager: v.string(), tokenId: v.string(),
    label: v.string(), gauge: v.optional(v.string()), intervalMin: v.float64(), compound: v.optional(v.boolean()),
  },
  handler: async (ctx, a) => {
    const address = a.address.toLowerCase();
    const pm = a.positionManager.toLowerCase();
    const now = Date.now();
    const rows = await ctx.db.query("autoRebalances").withIndex("by_address", (q) => q.eq("address", address)).collect();
    const existing = rows.find((r) => r.chainId === a.chainId && r.positionManager === pm && r.tokenId === a.tokenId);
    const fields = {
      wallet: a.wallet.toLowerCase(), label: a.label, gauge: a.gauge?.toLowerCase(), intervalMin: a.intervalMin,
      active: true, status: "watching", note: undefined, failures: 0,
      ...(a.compound != null ? { compound: a.compound } : {}),
    };
    if (existing) { await schedule(ctx, existing, now + 5_000, fields); await passOn(ctx, { kind: "start", id: existing._id }); return existing._id; }
    const id = await ctx.db.insert("autoRebalances", {
      address, chainId: a.chainId, positionManager: pm, tokenId: a.tokenId, ...fields,
      nextCheckAt: now + 5_000, gen: 0, checks: 0, rebalances: 0, spentBtb: 0, createdAt: now, updatedAt: now,
    });
    const row = (await ctx.db.get(id))!;
    await schedule(ctx, row, now + 5_000);
    await passOn(ctx, { kind: "start", id });
    return id;
  },
});

/**
 * Create only: the job for a position that has never had one. Used without a signed session (every fact is
 * checked on chain first), so it must never touch an existing job: someone else cannot re-enable a job the
 * owner paused or change its interval. Null when an active job already exists; a stopped or paused one for the same
 * position is turned back on.
 */
export const createIfNew = internalMutation({
  args: {
    address: v.string(), wallet: v.string(), chainId: v.float64(), positionManager: v.string(), tokenId: v.string(),
    label: v.string(), gauge: v.optional(v.string()), intervalMin: v.float64(), compound: v.optional(v.boolean()),
  },
  handler: async (ctx, a) => {
    const pm = a.positionManager.toLowerCase();
    const same = await ctx.db.query("autoRebalances").withIndex("by_address", (q) => q.eq("address", a.address.toLowerCase())).collect();
    const existing = same.find((r) => r.chainId === a.chainId && r.positionManager === pm && r.tokenId === a.tokenId);
    if (existing?.active) return null;
    const now = Date.now();
    // A rebalance mints the new position a moment before its job moves to the new id: during that window the new
    // NFT would look unmanaged, and starting it would give one position two jobs.
    const lock = await ctx.db.query("rebalanceLocks").withIndex("by_chain", (q) => q.eq("chainId", a.chainId)).unique();
    if ((lock && lock.until > now) || same.some((r) => r.chainId === a.chainId && r.wallet === a.wallet.toLowerCase() && (r.lastRebalancedAt ?? 0) > now - 3 * 60_000)) {
      return "busy" as const;
    }
    // The same position back in its auto wallet (taken out, then moved in again): the owner's proven move turns its
    // old job back on with the new settings, keeping its history, instead of refusing it as "already set up".
    if (existing) {
      await schedule(ctx, existing, now + 5_000, {
        active: true, status: "watching", note: undefined, failures: 0,
        wallet: a.wallet.toLowerCase(), label: a.label, gauge: a.gauge?.toLowerCase(), intervalMin: a.intervalMin,
        ...(a.compound != null ? { compound: a.compound } : {}),
      });
      await passOn(ctx, { kind: "start", id: existing._id });
      return existing._id;
    }
    const id = await ctx.db.insert("autoRebalances", {
      address: a.address.toLowerCase(), chainId: a.chainId, positionManager: pm, tokenId: a.tokenId,
      wallet: a.wallet.toLowerCase(), label: a.label, gauge: a.gauge?.toLowerCase(), intervalMin: a.intervalMin,
      active: true, status: "watching", note: undefined, failures: 0,
      ...(a.compound != null ? { compound: a.compound } : {}),
      nextCheckAt: now + 5_000, gen: 0, checks: 0, rebalances: 0, spentBtb: 0, createdAt: now, updatedAt: now,
    });
    const row = (await ctx.db.get(id))!;
    await schedule(ctx, row, now + 5_000);
    await passOn(ctx, { kind: "start", id });
    return id;
  },
});

// ── Checker plumbing ────────────────────────────────────────────────────────

export const get = internalQuery({
  args: { id: v.id("autoRebalances") },
  handler: (ctx, { id }) => ctx.db.get(id),
});

/** Every job not stopped (watching, short or paused) whose position the app believes is staked. */
export const stakedJobs = internalQuery({
  args: {},
  handler: async (ctx) => (await ctx.db.query("autoRebalances").collect()).filter((r) => r.status !== "stopped" && !!r.gauge),
});

/** Position ids every other job of this owner tracks on this manager, whatever its state, so a search for a lost
 * position's replacement can never take over a position that belongs to another job. */
export const trackedIds = internalQuery({
  args: { address: v.string(), chainId: v.float64(), positionManager: v.string(), except: v.id("autoRebalances") },
  handler: async (ctx, a) => (await ctx.db.query("autoRebalances").withIndex("by_address", (q) => q.eq("address", a.address)).collect())
    .filter((r) => r._id !== a.except && r.chainId === a.chainId && r.positionManager.toLowerCase() === a.positionManager.toLowerCase())
    .map((r) => r.tokenId),
});

export const available = internalQuery({
  args: { address: v.string() },
  handler: async (ctx, { address }) => (await availableFor(ctx, address)).total,
});

/** Whether a rebalance or compound of `cost` BTB can be paid: a free action left, or the balance. */
export const canPay = internalQuery({
  args: { address: v.string(), cost: v.float64() },
  handler: async (ctx, { address, cost }) => (await freeLeft(ctx, address)) > 0 || (await availableFor(ctx, address)).total >= cost,
});

/**
 * A check read the position. Charges CHECK_BTB unless this is a retry of a
 * check already paid for. Pauses the row, and returns false, when the balance
 * cannot pay for the check.
 */
export const recordCheck = internalMutation({
  args: { id: v.id("autoRebalances"), gen: v.float64(), inRange: v.boolean(), charge: v.boolean(), snapshot: v.optional(v.string()), staked: v.optional(v.boolean()), pool: v.optional(v.string()) },
  handler: async (ctx, a) => {
    const row = await ctx.db.get(a.id);
    if (!row || row.gen !== a.gen || !row.active) return { ok: false, stale: true };
    // Checks are free while the owner still has free actions to try it with.
    const charge = a.charge && (await freeLeft(ctx, row.address)) === 0;
    if (charge && !(await spendCredit(ctx, row.address, CHECK_BTB))) {
      await ctx.db.patch(row._id, { active: false, status: "paused", note: "Your BTB balance ran out. Top up to resume.", updatedAt: Date.now() });
      return { ok: false, stale: false, broke: true };
    }
    await ctx.db.patch(row._id, {
      lastInRange: a.inRange, lastCheckedAt: Date.now(), failures: 0, updatedAt: Date.now(),
      ...(a.snapshot ? { snapshot: a.snapshot, snapshotStaked: a.staked, lastFullAt: Date.now() } : {}),
      ...(a.pool ? { pool: a.pool.toLowerCase() } : {}),
      ...(a.charge ? { checks: row.checks + 1 } : {}),
      ...(charge ? { spentBtb: row.spentBtb + CHECK_BTB } : {}),
    });
    return { ok: true, stale: false };
  },
});

/** Where the row stands after a check, and when it is checked next. */
export const settle = internalMutation({
  args: { id: v.id("autoRebalances"), gen: v.float64(), status: v.string(), note: v.optional(v.string()), nextInMs: v.float64(), retry: v.optional(v.boolean()) },
  handler: async (ctx, a) => {
    const row = await ctx.db.get(a.id);
    if (!row || row.gen !== a.gen || !row.active) return;
    const at = Date.now() + a.nextInMs;
    const gen = row.gen + 1;
    await ctx.db.patch(row._id, { status: a.status, note: a.note, nextCheckAt: at, gen, retryNext: !!a.retry, updatedAt: Date.now() });
    await timer(ctx, row._id, at, gen, a.retry);
  },
});

/** A read or transaction failed. Pauses after `max` in a row. */
export const recordFailure = internalMutation({
  args: { id: v.id("autoRebalances"), gen: v.float64(), note: v.string(), max: v.float64(), nextInMs: v.float64() },
  handler: async (ctx, a) => {
    const row = await ctx.db.get(a.id);
    if (!row || row.gen !== a.gen || !row.active) return { paused: false };
    const failures = row.failures + 1;
    if (failures >= a.max) {
      await ctx.db.patch(row._id, { failures, active: false, status: "paused", note: a.note, gen: row.gen + 1, updatedAt: Date.now() });
      return { paused: true };
    }
    const at = Date.now() + a.nextInMs;
    const gen = row.gen + 1;
    await ctx.db.patch(row._id, { failures, note: a.note, nextCheckAt: at, gen, retryNext: false, updatedAt: Date.now() });
    await timer(ctx, row._id, at, gen);
    return { paused: false };
  },
});

/** The position left the wallet (the owner took it out): stop quietly. */
/**
 * Server only (npx convex run): restart a job the checker stopped by mistake, for example after a support gap for its
 * DEX was fixed. The position has not moved, so it resumes exactly where it was.
 */
export const restart = internalMutation({
  args: { id: v.id("autoRebalances") },
  handler: async (ctx, { id }) => {
    const row = await ctx.db.get(id);
    if (!row || row.active) return { ok: false as const };
    await schedule(ctx, row, Date.now() + 5_000, { active: true, status: "watching", note: undefined, failures: 0 });
    await passOn(ctx, { kind: "change", id, change: { active: true } });
    return { ok: true as const };
  },
});

export const markGone = internalMutation({
  args: { id: v.id("autoRebalances"), note: v.string() },
  handler: async (ctx, { id, note }) => {
    const row = await ctx.db.get(id);
    if (row) await ctx.db.patch(id, { active: false, status: "stopped", note, gen: row.gen + 1, updatedAt: Date.now() });
  },
});

/**
 * A rebalance gives the position a new id. Move the owner's tag on the old id (key `chainId:protocol:tokenId`) to the
 * new one, so a label set on a position stays with it across rebalances.
 */
export async function carryTags(ctx: MutationCtx, owner: string, chainId: number, oldId: string, newId: string) {
  if (oldId === newId) return;
  const rows = await ctx.db.query("positionTags").withIndex("by_address", (q) => q.eq("address", owner.toLowerCase())).collect();
  for (const r of rows) {
    const [c, protocol, id] = r.key.split(":");
    if (c === String(chainId) && id === oldId && protocol) await ctx.db.patch(r._id, { key: `${c}:${protocol}:${newId}`, updatedAt: Date.now() });
  }
}

/** The position was rebuilt by someone other than the agent (the owner, from the wallet): follow it, no charge. */
export const followPosition = internalMutation({
  args: { id: v.id("autoRebalances"), tokenId: v.string() },
  handler: async (ctx, { id, tokenId }) => {
    const row = await ctx.db.get(id);
    if (!row) return;
    await carryTags(ctx, row.address, row.chainId, row.tokenId, tokenId);
    await ctx.db.patch(id, { tokenId, updatedAt: Date.now() });
  },
});

/** A rebalance landed on-chain: follow the new position and charge for it. */
export const recordRebalance = internalMutation({
  args: { id: v.id("autoRebalances"), newTokenId: v.string(), staked: v.boolean() },
  handler: async (ctx, a) => {
    const row = await ctx.db.get(a.id);
    if (!row) return null;
    // Checked before sending; if the balance moved meanwhile, take what is there and pause.
    const { paid, btb } = await payAction(ctx, row.address, rebalanceBtb(row.chainId));
    await carryTags(ctx, row.address, row.chainId, row.tokenId, a.newTokenId);
    await ctx.db.patch(row._id, {
      tokenId: a.newTokenId, lastRebalancedAt: Date.now(), lastInRange: true, rebalances: row.rebalances + 1,
      spentBtb: row.spentBtb + btb, gauge: a.staked ? row.gauge : undefined, updatedAt: Date.now(),
      ...(paid ? {} : { active: false, status: "paused", note: "Your BTB balance ran out. Top up to resume.", gen: row.gen + 1 }),
    });
    // Every completed agent rebalance earns the owner XP, which counts toward this week's reward share.
    const user = await ctx.db.query("users").withIndex("by_wallet", (q) => q.eq("walletAddress", row.address)).unique();
    if (user) {
      await ctx.db.patch(user._id, { points: user.points + REBALANCE_XP });
      await addEpochPoints(ctx, row.address, REBALANCE_XP, false, `Agent rebalanced ${row.label}`, "rebalance");
    }
    return { btb, freeLeft: await freeLeft(ctx, row.address) };
  },
});

/** One agent transaction per chain at a time. */
export const acquireLock = internalMutation({
  args: { chainId: v.float64(), ms: v.float64() },
  handler: async (ctx, { chainId, ms }) => {
    if (autoMoved()) return false; // the Rust server has the agent's nonces now
    const now = Date.now();
    const lock = await ctx.db.query("rebalanceLocks").withIndex("by_chain", (q) => q.eq("chainId", chainId)).unique();
    if (lock && lock.until > now) return false;
    if (lock) await ctx.db.patch(lock._id, { until: now + ms });
    else await ctx.db.insert("rebalanceLocks", { chainId, until: now + ms });
    return true;
  },
});

export const releaseLock = internalMutation({
  args: { chainId: v.float64() },
  handler: async (ctx, { chainId }) => {
    const lock = await ctx.db.query("rebalanceLocks").withIndex("by_chain", (q) => q.eq("chainId", chainId)).unique();
    if (lock) await ctx.db.patch(lock._id, { until: 0 });
  },
});

/** Safety net: an active row whose scheduled check never ran (a restart) is checked again. */
export const sweep = internalMutation({
  args: {},
  handler: async (ctx) => {
    if (autoMoved()) return;
    const now = Date.now();
    const overdue = await ctx.db.query("autoRebalances")
      .withIndex("by_active_next", (q) => q.eq("active", true).lt("nextCheckAt", now - 15 * 60_000)).take(200);
    for (const row of overdue) await schedule(ctx, row, now + Math.floor(Math.random() * 60_000));
  },
});

// ── Batched checks (convex/autoRebalanceBatch.ts) ───────────────────────────

/**
 * Live mode: take up to `limit` due rows for this sweep. Each one's generation moves on, so any older timer or a
 * second sweep does nothing with it, and it is leased for 10 minutes: a sweep that dies half way leaves it to be
 * picked up again, never checked twice.
 */
export const claimDue = internalMutation({
  args: { limit: v.float64() },
  handler: async (ctx, { limit }) => {
    const now = Date.now();
    const due = await ctx.db.query("autoRebalances").withIndex("by_active_next", (q) => q.eq("active", true).lte("nextCheckAt", now)).take(limit);
    const out = [];
    for (const r of due) {
      const gen = r.gen + 1;
      await ctx.db.patch(r._id, { gen, nextCheckAt: now + 10 * 60_000, updatedAt: now });
      out.push({
        id: r._id, gen, chainId: r.chainId, positionManager: r.positionManager, tokenId: r.tokenId, wallet: r.wallet,
        gauge: r.gauge ?? null, compound: !!r.compound, snapshot: r.snapshot ?? null, pool: r.pool ?? null,
        lastFullAt: r.lastFullAt ?? 0, retry: !!r.retryNext,
      });
    }
    return out;
  },
});

/**
 * In range with nothing else to do: charge the check exactly as a full check would (free while trial actions are left,
 * then CHECK_BTB) and set the next one, all in one write per row. A row whose generation moved on is skipped.
 */
export const fastSettle = internalMutation({
  args: { items: v.array(v.object({ id: v.id("autoRebalances"), gen: v.float64() })) },
  handler: async (ctx, { items }) => {
    const now = Date.now();
    let settled = 0;
    for (const it of items) {
      const row = await ctx.db.get(it.id);
      if (!row || row.gen !== it.gen || !row.active) continue;
      const charge = (await freeLeft(ctx, row.address)) === 0;
      if (charge && !(await spendCredit(ctx, row.address, CHECK_BTB))) {
        await ctx.db.patch(row._id, { active: false, status: "paused", note: "Your BTB balance ran out. Top up to resume.", gen: row.gen + 1, updatedAt: now });
        const message = `${row.label}: auto-rebalance paused, your BTB balance ran out.`;
        await ctx.db.insert("alertEvents", { address: row.address, kind: "auto", label: row.label, message, createdAt: now });
        await ctx.scheduler.runAfter(0, internal.pushActions.sendPush, { address: row.address, title: "Auto-rebalance paused", body: message, url: "/portfolio" });
        continue;
      }
      await ctx.db.patch(row._id, {
        lastInRange: true, lastCheckedAt: now, failures: 0, checks: row.checks + 1,
        ...(charge ? { spentBtb: row.spentBtb + CHECK_BTB } : {}),
        status: "watching", note: undefined, nextCheckAt: now + row.intervalMin * 60_000, gen: row.gen + 1, retryNext: false, updatedAt: now,
      });
      settled++;
    }
    return settled;
  },
});

/** Shadow mode: every active row, as the batch checker would see it. */
export const activeForShadow = internalQuery({
  args: {},
  handler: async (ctx) => {
    const rows = await ctx.db.query("autoRebalances").withIndex("by_active_next", (q) => q.eq("active", true)).collect();
    return rows.map((r) => ({
      id: r._id, chainId: r.chainId, positionManager: r.positionManager, tokenId: r.tokenId, wallet: r.wallet,
      gauge: r.gauge ?? null, compound: !!r.compound, snapshot: r.snapshot ?? null, pool: r.pool ?? null,
      lastFullAt: r.lastFullAt ?? 0, lastCheckedAt: r.lastCheckedAt ?? 0, lastInRange: r.lastInRange ?? null, label: r.label,
    }));
  },
});

export const recordShadow = internalMutation({
  args: { compared: v.float64(), agree: v.float64(), disagree: v.float64(), fastEligible: v.float64(), active: v.float64(), details: v.string() },
  handler: async (ctx, a) => {
    await ctx.db.insert("checkerShadow", { ...a, at: Date.now() });
    // Keep about three days.
    const old = await ctx.db.query("checkerShadow").withIndex("by_at", (q) => q.lt("at", Date.now() - 3 * 86_400_000)).take(100);
    for (const r of old) await ctx.db.delete(r._id);
  },
});
