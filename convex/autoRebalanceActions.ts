import { action, internalAction, type ActionCtx } from "./_generated/server";
import { internal } from "./_generated/api";
import { v } from "convex/values";
import type { Id } from "./_generated/dataModel";
import {
  BaseError, ContractFunctionRevertedError, createPublicClient, createWalletClient, decodeErrorResult, encodeFunctionData, defineChain, encodeAbiParameters, fallback, http, isAddress, parseAbi,
  parseEventLogs, type Chain, type PublicClient, type TransactionReceipt,
} from "viem";
import { base } from "viem/chains";
import { privateKeyToAccount } from "viem/accounts";
import { getChainClient } from "../src/lib/chainClient";
import { chainTransport, logRpcs, rpcUrls } from "../src/lib/chainRpc";
import { fetchV3Positions } from "../src/protocols/dexs/uniswap";
import { AERODROME_CL_DEPLOYMENTS, aeroDeploymentFor } from "../src/protocols/dexs/aerodrome";
import { GIGA_TOKEN, GIGA_V3_DEPLOYMENT, UP_V3_DEPLOYMENT, ALANDALE_CL_DEPLOYMENT } from "../src/protocols/dexs/robinhood";
import { uniswapV3DeploymentForChain, type V3Deployment } from "../src/protocols/dexs/uniswap/v3/addresses";
import { poolAddressOf } from "../src/protocols/dexs/uniswap/v3/pool";
import type { LiquidityPosition } from "../src/protocols/types";
import {
  AERO_PM, AERO_NEW_TOKEN, ADAPTER_ERRORS_ABI, AUTO_STABLES, AUTO_WETH, Action, KYBER_CHAIN, KYBER_ROUTER, REWARD_COMPOUND_CHAINS, REWARD_TOKEN, CHECK_INTERVALS, COMPOUND_COOLDOWN_MS, FACTORY_ABI, REBALANCE_AGENT,
  V6, V6_REGISTRY, WALLET_ABI, ALANDALE, MIN_LUTE_CLAIM, REWARD_CLAIM_EVERY_MS, claimRewardParams, adapterFor, collectParams, compoundBtb, compoundMinUsd, compoundParams, gaugeParams,
  AGENT_BATCH_ABI, GROW_OBSERVATIONS_ABI, MIN_OBSERVATIONS, encodeAgentBatch, hasPriceHistory, isFarmManager, observationsNext, type AgentStep, sweepStep, lpConfig, packPosition, unpackPosition, rebalanceBtb, rebalanceParams, stakeAdapterFor,
} from "./autoRebalanceConfig";
import { loadLiveRpcs } from "./liveRpcs";
import { autoMoved } from "./autoMove";
import { firstGood, freshClients, receiptAnywhere } from "../src/lib/freshReads";

/** Reads or sends that fail this many times in a row pause the row. */
const MAX_FAILURES = 6;
/** A failed read is retried after this long, not a full interval. */
const RETRY_MS = 5 * 60_000;
/** Ticks this close to the end of the V3 price scale (887272) mean a pool's price was pushed off the map, not traded there. */
const EDGE_TICK = 880_000;
const POOL_LIQUIDITY_ABI = [{ name: "liquidity", type: "function", stateMutability: "view", inputs: [], outputs: [{ type: "uint128" }] }] as const;

const robinhood = defineChain({
  id: 4663,
  name: "Robinhood Chain",
  nativeCurrency: { name: "Ether", symbol: "ETH", decimals: 18 },
  rpcUrls: { default: { http: ["https://rpc.mainnet.chain.robinhood.com/"] } },
});

/** Transactions go through endpoints that accept them; public read-only proxies refuse sends. */
const SEND_TRANSPORT: Record<number, ReturnType<typeof fallback>> = {
  // Built when used, not at load: Base's list is the tested one, installed by loadLiveRpcs at the start of each run.
  get 8453() { return chainTransport(8453) as ReturnType<typeof fallback>; },
  4663: fallback([http("https://rpc.mainnet.chain.robinhood.com/"), http("https://robinhood.api.pocket.network")]),
};
const CHAINS: Record<number, Chain> = { 8453: base, 4663: robinhood };

/** Each chain's own public endpoint, always asked for receipts alongside the tested list. */
const OFFICIAL_RPC: Record<number, string> = { 8453: "https://mainnet.base.org", 4663: "https://rpc.mainnet.chain.robinhood.com/" };

/**
 * Wait for a receipt by asking several RPCs at once and taking the first that has it. One waited-on fallback
 * transport is not enough: an endpoint that keeps answering "no receipt yet" is never skipped, so a transaction that
 * landed was reported as timed out (2026-10-22, an unstake confirmed in a block while the wait gave up).
 */
async function receiptOf(chainId: number, hash: `0x${string}`, timeoutMs = 180_000): Promise<TransactionReceipt> {
  const urls = [...new Set([OFFICIAL_RPC[chainId], ...rpcUrls(chainId).slice(0, 4)].filter(Boolean))];
  const clients = urls.map((u) => createPublicClient({ chain: CHAINS[chainId], transport: http(u, { timeout: 10_000 }) }));
  const end = Date.now() + timeoutMs;
  while (Date.now() < end) {
    const found = await Promise.any(clients.map(async (c) => {
      const r = await c.getTransactionReceipt({ hash });
      if (!r) throw new Error("not yet");
      return r;
    })).catch(() => null);
    if (found) return found;
    await new Promise((r) => setTimeout(r, 3_000));
  }
  throw new Error(`No receipt for ${hash} after ${Math.round(timeoutMs / 1000)}s`);
}

const GAUGE_ABI = parseAbi([
  "function stakedContains(address depositor, uint256 tokenId) view returns (bool)",
]);
const FARM_ABI = parseAbi([
  "function userPositionInfos(uint256 tokenId) view returns (uint128 liquidity, int24 tickLower, int24 tickUpper, uint256 rewardGrowthInside, uint256 reward, address user, uint256 pid, uint40 lastLiquidityChange)",
]);

/** Whether the wallet has this position staked in `stake`: an Aerodrome-style gauge, or Giga's farm. */
async function stakedIn(client: PublicClient, chainId: number, pm: string, stake: string, holder: string, wallet: string, tokenId: bigint) {
  if (holder.toLowerCase() !== stake.toLowerCase()) return false;
  if (isFarmManager(chainId, pm)) {
    const info = await client.readContract({ address: stake as `0x${string}`, abi: FARM_ABI, functionName: "userPositionInfos", args: [tokenId] });
    return info[5].toLowerCase() === wallet.toLowerCase();
  }
  return client.readContract({ address: stake as `0x${string}`, abi: GAUGE_ABI, functionName: "stakedContains", args: [wallet as `0x${string}`, tokenId] });
}
const GAUGE_VOTER_ABI = parseAbi([
  "function voter() view returns (address)",
  "function isAlive(address gauge) view returns (bool)",
]);

/**
 * Whether a gauge's own voter has killed it. Aero's launch (2026-10-22) killed every old Aerodrome gauge: rewards
 * stopped, and staked concentrated liquidity hands its fees to the gauge, so a position left there earns nothing.
 * False when the voter cannot be read (a farm, or another design): only a voter that says so counts.
 */
async function gaugeDead(client: PublicClient, gauge: `0x${string}`): Promise<boolean> {
  try {
    const voter = await client.readContract({ address: gauge, abi: GAUGE_VOTER_ABI, functionName: "voter" });
    return !(await client.readContract({ address: voter, abi: GAUGE_VOTER_ABI, functionName: "isAlive", args: [gauge] }));
  } catch {
    return false;
  }
}

/** Take a position out of a killed gauge and forget the gauge, so it is never restaked there. Gas is ours, no BTB. */
async function leaveDeadGauge(ctx: ActionCtx, client: PublicClient, job: { _id: Id<"autoRebalances">; chainId: number; wallet: string; positionManager: string; tokenId: string; gauge?: string }): Promise<boolean> {
  const gauge = job.gauge as `0x${string}`;
  const send = sender(client, job.chainId, job.wallet as `0x${string}`);
  console.log("[dead gauge] unstaking", job._id, job.tokenId);
  const r = await send(stakeAdapterFor(job.chainId, job.positionManager), gaugeParams(Action.Unstake, gauge, BigInt(job.tokenId)));
  if (!r.ok) { console.warn("[dead gauge] unstake refused", job._id, r.name, r.message); return false; }
  await ctx.runMutation(internal.autoRebalance.learnGauge, { id: job._id, gauge: null });
  console.log("[dead gauge] unstaked", job._id, job.tokenId, "from", gauge);
  return true;
}

/** One pass over every Base job still staked: unstake those whose gauge was killed. Run by hand after Aero's launch. */
export const leaveDeadGauges = internalAction({
  args: { dryRun: v.optional(v.boolean()), only: v.optional(v.string()) },
  handler: async (ctx, { dryRun, only }) => {
    await loadLiveRpcs(ctx);
    const jobs = (await ctx.runQuery(internal.autoRebalance.stakedJobs, {}))
      .filter((j) => !isFarmManager(j.chainId, j.positionManager) && (!only || j.tokenId === only));
    const out: { id: string; tokenId: string; gauge: string; result: string }[] = [];
    for (const job of jobs) {
      const client = getChainClient(job.chainId);
      if (!client || !job.gauge) continue;
      if (!(await gaugeDead(client, job.gauge as `0x${string}`))) continue;
      // Already back in the wallet (an earlier pass landed but its receipt was missed): only the record is stale.
      const holder = await client.readContract({ address: job.positionManager as `0x${string}`, abi: NFT_ABI, functionName: "ownerOf", args: [BigInt(job.tokenId)] }).catch(() => null);
      if (holder?.toLowerCase() === job.wallet.toLowerCase()) {
        if (!dryRun) await ctx.runMutation(internal.autoRebalance.learnGauge, { id: job._id, gauge: null });
        out.push({ id: job._id, tokenId: job.tokenId, gauge: job.gauge, result: "already unstaked" });
        continue;
      }
      const result = dryRun ? "dead" : (await leaveDeadGauge(ctx, client, job)) ? "unstaked" : "refused";
      out.push({ id: job._id, tokenId: job.tokenId, gauge: job.gauge, result });
    }
    return out;
  },
});

const NFT_ABI = parseAbi([
  "function ownerOf(uint256 tokenId) view returns (address)",
  "event Transfer(address indexed from, address indexed to, uint256 indexed tokenId)",
]);
const RUN_ABI = [...WALLET_ABI, ...ADAPTER_ERRORS_ABI];

/** Blocks per log query: public Base RPCs cap a range at 2,000 blocks; Robinhood Chain's take far more. */
const LOG_CHUNK: Record<number, bigint> = { 8453: 2_000n };
const MAX_LOG_QUERIES = 60;

/**
 * Where a burned position went. A rebalance burns the tracked NFT and mints its successor to the wallet in the same
 * transaction, so a check that finds the tracked id gone first looks for that burn, from the last check that saw the
 * position. This catches a rebalance that landed while its receipt never reached us (an RPC timeout makes the send
 * throw, so the new id was never saved). Follows a few hops, in order. A hop is billed only when the BTB agent sent it.
 */
async function successorsOf(readClient: PublicClient, pm: `0x${string}`, wallet: `0x${string}`, tokenId: bigint, sinceMs: number) {
  // Log searches go to the tested endpoints that accept wide ranges, in the largest range all of them take.
  const wide = logRpcs(readClient.chain?.id ?? 0);
  const client = wide ? createPublicClient({ chain: readClient.chain, transport: fallback(wide.urls.map((u) => http(u, { timeout: 15_000 })), { retryCount: 1 }) }) as PublicClient : readClient;
  const latest = await client.getBlock();
  const earlier = await client.getBlock({ blockNumber: latest.number > 1000n ? latest.number - 1000n : 0n });
  const msPerBlock = Math.max(1, (Number(latest.timestamp - earlier.timestamp) * 1000) / Number(latest.number - earlier.number || 1n));
  const back = BigInt(Math.ceil(Math.max(0, Date.now() - sinceMs) / msPerBlock));
  const chunk = wide ? BigInt(wide.range) : LOG_CHUNK[client.chain?.id ?? 0] ?? 50_000n;
  const fromBlock = latest.number > back ? latest.number - back : 0n;
  const event = NFT_ABI[1];
  const hops: { tokenId: bigint; byAgent: boolean }[] = [];
  let id = tokenId;
  for (let hop = 0; hop < 5; hop++) {
    let burn = null;
    for (let start = fromBlock, n = 0; start <= latest.number && n < MAX_LOG_QUERIES && !burn; start += chunk, n++) {
      const end = start + chunk - 1n < latest.number ? start + chunk - 1n : latest.number;
      const logs = await client.getLogs({ address: pm, event, args: { from: wallet, to: "0x0000000000000000000000000000000000000000", tokenId: id }, fromBlock: start, toBlock: end });
      burn = logs[0] ?? null;
    }
    if (!burn) break;
    const receipt = await client.getTransactionReceipt({ hash: burn.transactionHash });
    const minted = parseEventLogs({ abi: NFT_ABI, eventName: "Transfer", logs: receipt.logs }).find((l) =>
      l.address.toLowerCase() === pm.toLowerCase() && /^0x0{40}$/.test(l.args.from) && l.args.to.toLowerCase() === wallet.toLowerCase());
    if (!minted) break;
    id = minted.args.tokenId;
    hops.push({ tokenId: id, byAgent: receipt.from.toLowerCase() === REBALANCE_AGENT.toLowerCase() });
    const alive = await client.readContract({ address: pm, abi: NFT_ABI, functionName: "ownerOf", args: [id] }).then(() => true, () => false);
    if (alive) return hops;
  }
  return null;
}

const STAKED_VALUES_ABI = parseAbi(["function stakedValues(address depositor) view returns (uint256[])"]);
const ENUMERABLE_ABI = parseAbi(["function balanceOf(address owner) view returns (uint256)", "function tokenOfOwnerByIndex(address owner, uint256 index) view returns (uint256)"]);

/**
 * A lost position's replacement, found without logs: the newest position in the same pool (same pair and fee tier or
 * tick spacing, with liquidity) that the wallet holds or has staked in the job's gauge or farm, and that no other job
 * tracks. The fallback for when the burn cannot be found in the logs (a lagging or refusing RPC right after a
 * rebalance). Throws when a holding cannot be read, so the caller retries instead of giving up.
 */
async function replacementFor(
  client: PublicClient, d: V3Deployment, wallet: `0x${string}`, pm: `0x${string}`,
  job: { snapshot?: string; gauge?: string }, taken: Set<string>,
): Promise<bigint | null> {
  if (!job.snapshot) return null;
  const old = unpackPosition<LiquidityPosition>(job.snapshot);
  const enumerate = async (holder: `0x${string}`) => {
    const n = await client.readContract({ address: holder, abi: ENUMERABLE_ABI, functionName: "balanceOf", args: [wallet] });
    return Promise.all(Array.from({ length: Number(n) }, (_, i) =>
      client.readContract({ address: holder, abi: ENUMERABLE_ABI, functionName: "tokenOfOwnerByIndex", args: [wallet, BigInt(i)] })));
  };
  const ids = [...await enumerate(pm)];
  if (job.gauge) {
    const g = job.gauge as `0x${string}`;
    // Aerodrome and UP gauges list a depositor's ids; a MasterChef farm enumerates them like an NFT.
    const staked = await client.readContract({ address: g, abi: STAKED_VALUES_ABI, functionName: "stakedValues", args: [wallet] })
      .catch(() => enumerate(g));
    ids.push(...staked);
  }
  const free = [...new Set(ids.map(String))].filter((id) => !taken.has(id)).map((id) => BigInt(id));
  if (free.length === 0) return null;
  const found = await fetchV3Positions(client, wallet, d, free);
  const same = found.filter((p) => p.liquidity > 0n
    && p.token0.toLowerCase() === old.token0.toLowerCase() && p.token1.toLowerCase() === old.token1.toLowerCase()
    && (old.tickSpacing != null && p.tickSpacing != null ? p.tickSpacing === old.tickSpacing : p.fee === old.fee));
  if (same.length === 0) return null;
  return same.map((p) => BigInt(p.id)).reduce((a, b) => (b > a ? b : a));
}

/** The DEX deployment behind a position manager this feature supports. */
export function deploymentFor(chainId: number, positionManager: string): V3Deployment | null {
  const pm = positionManager.toLowerCase();
  if (chainId === 8453) {
    const aero = AERODROME_CL_DEPLOYMENTS.find((d) => d.positionManager.toLowerCase() === pm);
    if (aero) return aero;
  }
  // Aero: one position manager address on every chain, a factory per chain.
  const aeroNew = aeroDeploymentFor(chainId);
  if (aeroNew && aeroNew.positionManager.toLowerCase() === pm) return aeroNew;
  if (chainId === 4663 && UP_V3_DEPLOYMENT.positionManager.toLowerCase() === pm) return UP_V3_DEPLOYMENT;
  if (chainId === 4663 && GIGA_V3_DEPLOYMENT.positionManager.toLowerCase() === pm) return GIGA_V3_DEPLOYMENT;
  if (chainId === 4663 && ALANDALE_CL_DEPLOYMENT.positionManager.toLowerCase() === pm) return ALANDALE_CL_DEPLOYMENT;
  const uni = uniswapV3DeploymentForChain(chainId);
  return uni && uni.positionManager.toLowerCase() === pm ? uni : null;
}

function agentAccount() {
  // Checked where the key is read, so nothing here can sign once the Rust server looks after the positions.
  if (autoMoved()) throw new Error("Auto management moved to the Rust API");
  const key = process.env.REBALANCE_AGENT_KEY;
  if (!key) throw new Error("REBALANCE_AGENT_KEY is not set");
  const account = privateKeyToAccount(key as `0x${string}`);
  if (account.address.toLowerCase() !== REBALANCE_AGENT.toLowerCase()) throw new Error("Agent key does not match REBALANCE_AGENT");
  return account;
}

/** Name of the custom error a reverted simulation carried, if any. */
function revertName(e: unknown): string | null {
  if (!(e instanceof BaseError)) return null;
  const r = e.walk((err) => err instanceof ContractFunctionRevertedError) as ContractFunctionRevertedError | null;
  return r?.data?.errorName ?? null;
}

/** Reverts that only mean "not now": the check waits for the next tick instead of counting a failure. */
const WAIT_REASONS: Record<string, string> = {
  PositionInRange: "Out of range, waiting for the price to settle outside the range.",
  PriceUnstable: "Out of range, waiting while the price moves fast.",
  CooldownActive: "Out of range, waiting for the cooldown since the last rebalance.",
  StakeTooRecent: "Out of range, waiting for the minimum stake time before it can be unstaked.",
  OracleUnavailable: "Out of range, waiting for enough price history.",
};

type Sent = { ok: true; logs: import("viem").Log[] } | { ok: false; name: string | null; message: string };


/**
 * The error name inside a plain eth_call revert, which a batch bubbles up
 * unchanged from the wallet. viem puts the revert data on a different layer
 * depending on the RPC (a RawContractError, or the RPC error itself), so every
 * layer is searched for it.
 */
function rawRevertName(e: unknown): string | null {
  if (!(e instanceof BaseError)) return null;
  let data: string | null = null;
  e.walk((x) => {
    const d = (x as { data?: unknown }).data;
    const hex = typeof d === "string" ? d : typeof (d as { data?: unknown })?.data === "string" ? (d as { data: string }).data : null;
    if (hex && /^0x[0-9a-fA-F]{8}/.test(hex)) { data = hex; return true; }
    return false;
  });
  if (!data) return revertName(e);
  try { return decodeErrorResult({ abi: RUN_ABI, data }).errorName; } catch { return null; }
}

/** Whether the agent's batch code is deployed on this chain; until it is, every step is its own transaction. */
async function batchReady(client: PublicClient): Promise<boolean> {
  const code = await client.getCode({ address: V6.agentBatch }).catch(() => undefined);
  return !!code && code !== "0x";
}


/**
 * Several wallet calls in one agent transaction, all or nothing (BTBAgentBatch
 * via EIP-7702). The wallet checks every call exactly as it checks a single
 * one. The first batch on a chain also points the agent address at the batch
 * code. Simulated first, so a refused batch costs no gas.
 */
function batchSender(client: PublicClient, chainId: number, wallet: `0x${string}`) {
  const account = agentAccount();
  const chain = CHAINS[chainId];
  const walletClient = createWalletClient({ account, chain, transport: SEND_TRANSPORT[chainId] });
  return async (steps: AgentStep[]): Promise<Sent> => {
    const data = encodeAgentBatch(wallet, steps);
    const code = await client.getCode({ address: account.address });
    if (code?.toLowerCase() !== `0xef0100${V6.agentBatch.slice(2).toLowerCase()}`) {
      const authorization = await walletClient.signAuthorization({ account, contractAddress: V6.agentBatch, executor: "self" });
      const hash = await walletClient.sendTransaction({
        account, chain, to: account.address, authorizationList: [authorization], gas: 150_000n,
        data: encodeFunctionData({ abi: AGENT_BATCH_ABI, functionName: "execute", args: [[]] }),
      });
      const r = await receiptOf(chainId, hash);
      if (r.status !== "success") return { ok: false, name: null, message: `agent delegation ${hash} reverted` };
    }
    try {
      await client.call({ account, to: account.address, data });
    } catch (e) {
      return { ok: false, name: rawRevertName(e), message: e instanceof Error ? e.message.slice(0, 160) : "simulation failed" };
    }
    const estimate = await client.estimateGas({ account, to: account.address, data });
    const hash = await walletClient.sendTransaction({ account, chain, to: account.address, data, gas: (estimate * 13n) / 10n });
    const receipt = await receiptOf(chainId, hash);
    if (receipt.status !== "success") return { ok: false, name: null, message: `transaction ${hash} reverted` };
    return { ok: true, logs: receipt.logs };
  };
}

/**
 * The agent's part of a rebalance, through the owner's wallet: unstake if the
 * position is staked, rebalance, and restake the new position when the owner
 * keeps it staked. Every transaction is simulated first, so a refusal costs no
 * gas. If the rebalance has to wait after an unstake, the old position is put
 * straight back in its gauge.
 */
/** Simulate, then send, one `run` through the owner's wallet as the agent. */
function sender(client: PublicClient, chainId: number, wallet: `0x${string}`) {
  const account = agentAccount();
  const walletClient = createWalletClient({ account, chain: CHAINS[chainId], transport: SEND_TRANSPORT[chainId] });
  const o = { wallet };
  return async (adapter: `0x${string}`, params: `0x${string}`): Promise<Sent> => {
    let request;
    try {
      ({ request } = await client.simulateContract({ account, address: o.wallet, abi: RUN_ABI, functionName: "run", args: [adapter, params] }));
    } catch (e) {
      return { ok: false, name: revertName(e), message: e instanceof Error ? e.message.slice(0, 160) : "simulation failed" };
    }
    // The estimate is exact for the simulated block; a rebalance that lands a
    // block later can need a little more, and an out-of-gas revert still costs
    // the gas. A margin is far cheaper than a failed transaction.
    const estimate = await client.estimateContractGas({ account, address: o.wallet, abi: RUN_ABI, functionName: "run", args: [adapter, params] });
    const hash = await walletClient.writeContract({ ...request, gas: (estimate * 13n) / 10n });
    const receipt = await receiptOf(chainId, hash);
    if (receipt.status !== "success") return { ok: false, name: null, message: `transaction ${hash} reverted` };
    return { ok: true, logs: receipt.logs };
  };
}

/** Whether the wallet holds any of these tokens (or WETH) loose, outside its positions. */
async function hasLoose(client: PublicClient, wallet: `0x${string}`, tokens: string[]): Promise<boolean> {
  const list = [...new Set(tokens.filter(Boolean).map((t) => t.toLowerCase()))] as `0x${string}`[];
  const balances = await Promise.all(list.map((t) => client.readContract({ address: t, abi: ERC20_ABI, functionName: "balanceOf", args: [wallet] }).catch(() => 0n)));
  return balances.some((b) => b > 0n);
}

/**
 * Before the agent touches a position, send every loose token in the wallet back to the owner (wallet version 4 and
 * up): the position's own pair, its reward token and WETH. A rebalance or compound is then built only from what that
 * position itself returns, never from leftovers, other positions' rewards or tokens sent to the wallet by mistake.
 * Skipped when there is nothing loose, so it costs no transaction or daily action for nothing. Never blocks the
 * action it precedes: an older wallet, or a refused sweep, simply goes ahead as before.
 */
async function sweepLoose(client: PublicClient, chainId: number, wallet: `0x${string}`, tokens: string[]) {
  try {
    const version = await client.readContract({ address: wallet, abi: VERSION_ABI, functionName: "VERSION" }).catch(() => 1n);
    if (version < 4n) return;

    const list = [...new Set([...tokens, AUTO_WETH[chainId]].filter(Boolean).map((t) => t!.toLowerCase()))] as `0x${string}`[];
    const balances = await Promise.all(list.map((t) => client.readContract({ address: t, abi: ERC20_ABI, functionName: "balanceOf", args: [wallet] }).catch(() => 0n)));
    const loose = list.filter((_, i) => balances[i] > 0n);
    if (loose.length === 0) return;
    const account = agentAccount();
    const walletClient = createWalletClient({ account, chain: CHAINS[chainId], transport: SEND_TRANSPORT[chainId] });
    const { request } = await client.simulateContract({ account, address: wallet, abi: WALLET_ABI, functionName: "sweepToOwner", args: [loose] });
    const hash = await walletClient.writeContract(request);
    await receiptOf(chainId, hash);
  } catch { /* the action below still runs; it only uses its own position's funds anyway */ }
}

/**
 * Make sure the pool is set to keep MIN_OBSERVATIONS price observations, growing it as the agent when it keeps
 * fewer. True when the pool is (now) set to keep enough, so the missing history only needs time to build up.
 */
async function growObservations(client: PublicClient, chainId: number, pool: `0x${string}`): Promise<boolean> {
  const next = await observationsNext(client as never, pool);
  if (next == null) return false;
  if (next >= MIN_OBSERVATIONS) return true;
  try {
    const account = agentAccount();
    const walletClient = createWalletClient({ account, chain: CHAINS[chainId], transport: SEND_TRANSPORT[chainId] });
    const { request } = await client.simulateContract({ account, address: pool, abi: GROW_OBSERVATIONS_ABI, functionName: "increaseObservationCardinalityNext", args: [MIN_OBSERVATIONS] });
    const hash = await walletClient.writeContract(request);
    const receipt = await receiptOf(chainId, hash);
    return receipt.status === "success";
  } catch { return false; }
}

const REWARDER_ABI = parseAbi(["function claimed(address user) view returns (uint256)"]);

/**
 * Alandale: fetch the wallet's signed LUTE total, claim what is waiting through the Algebra adapter, then send the
 * LUTE to the owner. The signature is bound to this wallet by the rewarder itself, so a wrong or tampered answer
 * only fails; nothing is trusted but availability. Returns the amount claimed, or 0n.
 */
async function claimAlgebraRewards(client: PublicClient, chainId: number, wallet: `0x${string}`, adapter: `0x${string}`): Promise<bigint> {
  const res = await fetch(`${ALANDALE.claimApi}?address=${wallet}`, { signal: AbortSignal.timeout(10_000) });
  if (!res.ok) return 0n;
  const body = (await res.json()) as { totalAmount?: unknown; deadline?: unknown; signature?: unknown };
  if (typeof body.totalAmount !== "string" || !/^\d+$/.test(body.totalAmount)) return 0n;
  if (typeof body.deadline !== "string" || !/^\d+$/.test(body.deadline)) return 0n;
  if (typeof body.signature !== "string" || !/^0x[0-9a-fA-F]{130}$/.test(body.signature)) return 0n;
  const total = BigInt(body.totalAmount), deadline = BigInt(body.deadline);
  if (deadline <= BigInt(Math.floor(Date.now() / 1000) + 120)) return 0n;
  const claimed = await client.readContract({ address: ALANDALE.rewarder, abi: REWARDER_ABI, functionName: "claimed", args: [wallet] });
  if (total - claimed < MIN_LUTE_CLAIM) return 0n;
  const r = await sender(client, chainId, wallet)(adapter, claimRewardParams(ALANDALE.rewarder, total, deadline, body.signature as `0x${string}`));
  if (!r.ok) return 0n;
  await sweepLoose(client, chainId, wallet, [ALANDALE.lute]);
  return total - claimed;
}

async function execute(
  client: PublicClient,
  o: { chainId: number; wallet: `0x${string}`; pm: `0x${string}`; adapter: `0x${string}`; tokenId: bigint; gauge?: `0x${string}`; stakedNow: boolean; token0: string; token1: string; compound: boolean },
) {
  const send = sender(client, o.chainId, o.wallet);
  const stakeAdapter = stakeAdapterFor(o.chainId, o.pm);
  const payTokens = [o.token0, o.token1, rewardFor(o.chainId, o.pm)?.address ?? '', AUTO_WETH[o.chainId] ?? ''];
  // Compound off, on a version 4 wallet: the position's fees are the owner's income, so the new position is built
  // from principal only. With compound on, fees stay in and go into the new position as before.
  const version = await client.readContract({ address: o.wallet, abi: VERSION_ABI, functionName: "VERSION" }).catch(() => 1n);
  const payOut = !o.compound && version >= 4n;
  const stop = (r: Extract<Sent, { ok: false }>) => ({
    newTokenId: null, staked: false,
    wait: r.name && WAIT_REASONS[r.name] ? WAIT_REASONS[r.name] : null,
    error: r.name ?? r.message,
  });

  if (await batchReady(client)) {
    // One transaction, all or nothing. Compound off: a staked position is unstaked, which brings its rewards into the
    // wallet; an unstaked one has its fees collected. Either way that income (and anything loose) is swept to the
    // owner before the rebalance, so the new position is built from principal only, then restaked. Done as separate
    // transactions, a collect that was refused left the fees in the position and the rebalance put them back in.
    // If the farm or gauge refuses the restake, rebalance anyway and leave the new position in the wallet; any other
    // refusal changes nothing at all.
    const sendBatch = batchSender(client, o.chainId, o.wallet);
    const deadline = BigInt(Math.floor(Date.now() / 1000) + 15 * 60);
    const before: AgentStep[] = [];
    if (o.stakedNow && o.gauge) before.push({ adapter: stakeAdapter, params: gaugeParams(Action.Unstake, o.gauge, o.tokenId) });
    if (payOut) {
      if (!o.stakedNow) before.push({ adapter: o.adapter, params: collectParams(o.pm, o.tokenId) });
      before.push(sweepStep(payTokens));
    } else if (version >= 4n && await hasLoose(client, o.wallet, payTokens)) {
      // Compound on: leftovers from earlier actions are still the owner's, never part of this position.
      before.unshift(sweepStep(payTokens));
    }
    const rebalance: AgentStep = { adapter: o.adapter, params: rebalanceParams(o.pm, o.tokenId, deadline) };
    const restake: AgentStep[] = o.gauge ? [{ adapter: stakeAdapter, params: gaugeParams(Action.Stake, o.gauge, 0n), newestOf: o.pm }] : [];
    let staked = !!o.gauge;
    let r = await sendBatch([...before, rebalance, ...restake]);
    if (!r.ok && o.gauge && !(r.name && WAIT_REASONS[r.name])) {
      const plain = await sendBatch([...before, rebalance]);
      if (plain.ok) { r = plain; staked = false; }
    }
    if (!r.ok) return stop(r);
    const minted = parseEventLogs({ abi: NFT_ABI, eventName: "Transfer", logs: r.logs }).find((l) =>
      l.address.toLowerCase() === o.pm.toLowerCase() && /^0x0{40}$/.test(l.args.from) && l.args.to.toLowerCase() === o.wallet.toLowerCase());
    if (!minted) return { newTokenId: null, staked: false, wait: null, error: "rebalance landed but no new position was found" };
    return { newTokenId: minted.args.tokenId, staked, wait: null, error: null };
  }

  // No batch code on this chain yet: the same order as separate transactions (unstake or collect, sweep, rebalance).
  let unstaked = false;
  if (o.stakedNow && o.gauge) {
    const r = await send(stakeAdapter, gaugeParams(Action.Unstake, o.gauge, o.tokenId));
    if (!r.ok) return stop(r);
    unstaked = true;
  }
  if (payOut && !o.stakedNow) await send(o.adapter, collectParams(o.pm, o.tokenId)).catch(() => null);
  await sweepLoose(client, o.chainId, o.wallet, payTokens);
  const deadline = BigInt(Math.floor(Date.now() / 1000) + 15 * 60);
  const r = await send(o.adapter, rebalanceParams(o.pm, o.tokenId, deadline));
  if (!r.ok) {
    if (unstaked && o.gauge) await send(stakeAdapter, gaugeParams(Action.Stake, o.gauge, o.tokenId)).catch(() => null);
    return stop(r);
  }
  const minted = parseEventLogs({ abi: NFT_ABI, eventName: "Transfer", logs: r.logs }).find((l) =>
    l.address.toLowerCase() === o.pm.toLowerCase() && /^0x0{40}$/.test(l.args.from) && l.args.to.toLowerCase() === o.wallet.toLowerCase());
  if (!minted) return { newTokenId: null, staked: false, wait: null, error: "rebalance landed but no new position was found" };
  const newTokenId = minted.args.tokenId;
  // A refused restake leaves the new position safe in the wallet, unstaked.
  const staked = o.gauge ? (await send(stakeAdapter, gaugeParams(Action.Stake, o.gauge, newTokenId)).catch(() => null))?.ok === true : false;
  return { newTokenId, staked, wait: null, error: null };
}

const ERC20_ABI = parseAbi(["function balanceOf(address) view returns (uint256)"]);
const VERSION_ABI = parseAbi(["function VERSION() view returns (uint256)"]);
const TARGET_ABI = parseAbi(["function isTarget(address) view returns (bool)"]);
const REGISTRY_ABI = parseAbi(["function isListedPool(address) view returns (bool)", "function oracleFor(address, address) view returns (address)"]);

let ethUsdCache: { at: number; usd: number } | null = null;
/** ETH in USD from DefiLlama, cached for 10 minutes. */
async function ethUsd(): Promise<number | null> {
  if (ethUsdCache && Date.now() - ethUsdCache.at < 10 * 60_000) return ethUsdCache.usd;
  try {
    const res = await fetch("https://coins.llama.fi/prices/current/coingecko:ethereum");
    const usd = (await res.json())?.coins?.["coingecko:ethereum"]?.price;
    if (typeof usd === "number" && usd > 0) { ethUsdCache = { at: Date.now(), usd }; return usd; }
  } catch { /* unpriced */ }
  return null;
}

/**
 * The USD value of a position's uncollected fees, from the pool's own price
 * and one side priced as a stablecoin or as ETH. Null when neither side can be
 * priced, in which case nothing is compounded.
 */
async function feesUsd(chainId: number, p: LiquidityPosition): Promise<number | null> {
  const known = async (token: string): Promise<number | null> => {
    const t = token.toLowerCase();
    if ((AUTO_STABLES[chainId] ?? []).includes(t)) return 1;
    if (AUTO_WETH[chainId] === t) return ethUsd();
    return null;
  };
  // Price of one whole token0 in token1.
  const price01 = Math.pow(1.0001, p.currentTick) * Math.pow(10, p.decimals0 - p.decimals1);
  let usd0 = await known(p.token0);
  let usd1 = await known(p.token1);
  if (usd0 == null && usd1 != null) usd0 = usd1 * price01;
  if (usd1 == null && usd0 != null && price01 > 0) usd1 = usd0 / price01;
  if (usd0 == null || usd1 == null) return null;
  return Number(p.fees0) / 10 ** p.decimals0 * usd0 + Number(p.fees1) / 10 ** p.decimals1 * usd1;
}

/**
 * Put a position's fees back into it through the owner's wallet. On a pool the
 * admin listed the agent collects first and then adds exactly what came out;
 * anywhere else the adapter itself limits the agent to the fees it collects.
 */
async function compoundFees(client: PublicClient, d: V3Deployment, o: { chainId: number; wallet: `0x${string}`; pm: `0x${string}`; adapter: `0x${string}`; tokenId: bigint; p: LiquidityPosition }) {
  const send = sender(client, o.chainId, o.wallet);
  await sweepLoose(client, o.chainId, o.wallet, [o.p.token0, o.p.token1]);
  const deadline = BigInt(Math.floor(Date.now() / 1000) + 15 * 60);
  const pool = await poolAddressOf(client, d, o.p.token0, o.p.token1, d.slipstream ? o.p.tickSpacing ?? o.p.fee : o.p.fee);
  const listed = await client.readContract({ address: V6_REGISTRY as `0x${string}`, abi: REGISTRY_ABI, functionName: "isListedPool", args: [pool] });
  if (!listed) return send(o.adapter, compoundParams(o.pm, o.tokenId, 0n, 0n, deadline));
  const bal = () => Promise.all([o.p.token0, o.p.token1].map((t) => client.readContract({ address: t, abi: ERC20_ABI, functionName: "balanceOf", args: [o.wallet] })));
  const before = await bal();
  const collected = await send(o.adapter, collectParams(o.pm, o.tokenId));
  if (!collected.ok) return collected;
  const after = await bal();
  return send(o.adapter, compoundParams(o.pm, o.tokenId, after[0] - before[0], after[1] - before[1], deadline));
}

const GAUGE_EARNED_ABI = parseAbi(["function earned(address account, uint256 tokenId) view returns (uint256)"]);
/** Aero's gauges take a list of ids. */
const AERO_EARNED_ABI = parseAbi(["function earned(address account, uint256[] tokenIds) view returns (uint256)"]);
const FARM_PENDING_ABI = parseAbi(["function pendingReward(uint256 tokenId) view returns (uint256)"]);

/** USD price from DefiLlama, cached for 10 minutes per key. */
const llamaCache = new Map<string, { at: number; usd: number }>();
async function llamaUsd(key: string): Promise<number | null> {
  const hit = llamaCache.get(key);
  if (hit && Date.now() - hit.at < 10 * 60_000) return hit.usd;
  try {
    const usd = (await (await fetch(`https://coins.llama.fi/prices/current/${key}`)).json())?.coins?.[key]?.price;
    if (typeof usd === "number" && usd > 0) { llamaCache.set(key, { at: Date.now(), usd }); return usd; }
  } catch { /* unpriced */ }
  return null;
}

const ORACLE_ABI = parseAbi(["function oracleFor(address,address) view returns (address)"]);
const POOL_HEAD_ABI = parseAbi([
  "function token0() view returns (address)",
  "function slot0() view returns (uint160 sqrtPriceX96, int24 tick, uint16, uint16, uint16, bool)",
]);
const DECIMALS_ABI = parseAbi(["function decimals() view returns (uint8)"]);

/**
 * A token's USD price from its BTB oracle pool against WETH, for tokens
 * DefiLlama does not cover (Robinhood Chain). Uses the pool's live tick.
 */
async function usdViaOracle(client: PublicClient, chainId: number, token: string): Promise<number | null> {
  // The registry's oracle pool against WETH, else against a stablecoin (GIGA only trades against USDG).
  for (const quote of [AUTO_WETH[chainId], ...(AUTO_STABLES[chainId] ?? [])]) {
    const pool = await client.readContract({ address: V6_REGISTRY as `0x${string}`, abi: ORACLE_ABI, functionName: "oracleFor", args: [token as `0x${string}`, quote as `0x${string}`] }).catch(() => null);
    if (!pool || /^0x0{40}$/.test(pool)) continue;
    const [t0, slot, decT, decQ, quoteUsd] = await Promise.all([
      client.readContract({ address: pool, abi: POOL_HEAD_ABI, functionName: "token0" }),
      client.readContract({ address: pool, abi: POOL_HEAD_ABI, functionName: "slot0" }),
      client.readContract({ address: token as `0x${string}`, abi: DECIMALS_ABI, functionName: "decimals" }),
      client.readContract({ address: quote as `0x${string}`, abi: DECIMALS_ABI, functionName: "decimals" }),
      quote === AUTO_WETH[chainId] ? ethUsd() : Promise.resolve(1),
    ]);
    if (quoteUsd == null) return null;
    // Pool price is token1 per token0 in raw units.
    const raw = Math.pow(1.0001, Number(slot[1]));
    const tokenIs0 = t0.toLowerCase() === token.toLowerCase();
    const quotePerToken = tokenIs0 ? raw * 10 ** (decT - decQ) : (1 / raw) * 10 ** (decT - decQ);
    return quotePerToken * quoteUsd;
  }
  return null;
}

async function usdOf(chainId: number, token: string, client?: PublicClient): Promise<number | null> {
  const t = token.toLowerCase();
  if ((AUTO_STABLES[chainId] ?? []).includes(t)) return 1;
  if (AUTO_WETH[chainId] === t) return ethUsd();
  if (chainId === 8453) return llamaUsd(`base:${t}`);
  return client ? usdViaOracle(client, chainId, t).catch(() => null) : null;
}

/**
 * Swap-adapter params for selling `amountIn` of `tokenIn` for `tokenOut` through
 * KyberSwap, output to the wallet. The route is only a suggestion: the wallet
 * still refuses anything below the time-weighted price less its slippage limit.
 */
async function kyberSwap(chainId: number, wallet: string, tokenIn: string, tokenOut: string, amountIn: bigint): Promise<`0x${string}` | null> {
  const chain = KYBER_CHAIN[chainId];
  if (!chain) return null;
  const base = `https://aggregator-api.kyberswap.com/${chain.slug}/api/v1`;
  const headers = { "x-client-id": "btb-finance", "content-type": "application/json" };
  const route = await (await fetch(`${base}/routes?tokenIn=${tokenIn}&tokenOut=${tokenOut}&amountIn=${amountIn}`, { headers })).json();
  if (route?.code !== 0 || !route.data?.routeSummary) return null;
  const built = await (await fetch(`${base}/route/build`, {
    method: "POST", headers,
    body: JSON.stringify({ routeSummary: route.data.routeSummary, sender: wallet, recipient: wallet, slippageTolerance: chain.slippageBps }),
  })).json();
  const data = built?.data?.data as `0x${string}` | undefined;
  if (built?.code !== 0 || !data || (built.data.routerAddress as string).toLowerCase() !== KYBER_ROUTER.toLowerCase()) return null;
  return encodeAbiParameters(
    [{ type: "address" }, { type: "address" }, { type: "address" }, { type: "uint256" }, { type: "bytes" }],
    [KYBER_ROUTER as `0x${string}`, tokenIn as `0x${string}`, tokenOut as `0x${string}`, amountIn, data],
  );
}

/** The reward a staked position earns: Giga's farm pays GIGA, gauges pay the chain's reward token. */
function rewardFor(chainId: number, pm: string): { address: string; symbol: string } | null {
  // Aero's gauges pay the new AERO; no entry for a chain means nothing to sell there yet.
  if (pm.toLowerCase() === AERO_PM) return AERO_NEW_TOKEN[chainId] ? { address: AERO_NEW_TOKEN[chainId], symbol: "AERO" } : null;
  return isFarmManager(chainId, pm) ? { address: GIGA_TOKEN.toLowerCase(), symbol: "GIGA" } : REWARD_TOKEN[chainId] ?? null;
}

/**
 * The token rewards are sold into first: the reward itself when the pair holds
 * it, else a pair token or WETH or a stablecoin the registry prices the reward
 * against. Every onward swap from the hub into a pair token also needs an
 * oracle, so a compound that could not finish is never started.
 */
async function rewardHub(client: PublicClient, chainId: number, reward: string, pair: string[]): Promise<string | null> {
  if (pair.includes(reward)) return reward;
  const oracle = (a: string, b: string) => client.readContract({ address: V6_REGISTRY as `0x${string}`, abi: REGISTRY_ABI, functionName: "oracleFor", args: [a as `0x${string}`, b as `0x${string}`] })
    .then((o) => !/^0x0{40}$/i.test(o)).catch(() => false);
  const candidates = [...new Set([...pair, AUTO_WETH[chainId], ...(AUTO_STABLES[chainId] ?? [])].map((t) => t.toLowerCase()))];
  for (const hub of candidates) {
    if (!(await oracle(reward, hub))) continue;
    const onward = await Promise.all(pair.filter((t) => t !== hub).map((t) => oracle(hub, t)));
    if (onward.every(Boolean)) return hub;
  }
  return null;
}

/**
 * Compound a staked position's rewards: unstake (which pays the rewards into
 * the wallet), sell them for the position's two tokens in its current mix, add
 * those to the position, and stake it again. The restake always runs, so a
 * failure half way leaves the position staked and the rest as spare tokens.
 * Works for gauges (AERO, UP) and Giga's farm (GIGA, sold through USDG).
 */
async function compoundRewards(client: PublicClient, d: V3Deployment, o: {
  chainId: number; wallet: `0x${string}`; pm: `0x${string}`; adapter: `0x${string}`; tokenId: bigint; p: LiquidityPosition; gauge: `0x${string}`; stakedNow: boolean;
}): Promise<{ ok: boolean; wait?: string | null; note?: string }> {
  const send = sender(client, o.chainId, o.wallet);
  const stakeAdapter = stakeAdapterFor(o.chainId, o.pm);
  const t0 = o.p.token0.toLowerCase(), t1 = o.p.token1.toLowerCase();
  const reward = rewardFor(o.chainId, o.pm)?.address.toLowerCase();
  if (!reward) return { ok: false, note: "No reward token here." };
  const pool = await poolAddressOf(client, d, o.p.token0, o.p.token1, d.slipstream ? o.p.tickSpacing ?? o.p.fee : o.p.fee);
  if (!(await client.readContract({ address: V6_REGISTRY as `0x${string}`, abi: REGISTRY_ABI, functionName: "isListedPool", args: [pool] }))) {
    return { ok: false, note: "Reward compounding works on pools BTB lists." };
  }
  const hub = await rewardHub(client, o.chainId, reward, [t0, t1]);
  if (!hub) return { ok: false, note: "BTB has no price feed to sell this reward into this pair yet." };
  // Each pair token's share of the position by value: how much of the hub goes into it.
  const [usd0, usd1] = await Promise.all([usdOf(o.chainId, t0, client), usdOf(o.chainId, t1, client)]);
  if (usd0 == null || usd1 == null) return { ok: false, note: "Could not price the pair." };
  const v0 = Number(o.p.amount0) / 10 ** o.p.decimals0 * usd0, v1 = Number(o.p.amount1) / 10 ** o.p.decimals1 * usd1;
  const share = { [t0]: v0 / Math.max(v0 + v1, 1e-12), [t1]: v1 / Math.max(v0 + v1, 1e-12) };

  const bal = (t: string) => client.readContract({ address: t as `0x${string}`, abi: ERC20_ABI, functionName: "balanceOf", args: [o.wallet] });
  await sweepLoose(client, o.chainId, o.wallet, [t0, t1, reward]);
  // Only this position's rewards: what arrives from its own unstake (and claim), measured from here. The wallet also
  // holds rewards other positions were paid when they were unstaked; those are theirs, never compounded into this one.
  const rewardBefore = await bal(reward);
  if (o.stakedNow) {
    const r = await send(stakeAdapter, gaugeParams(Action.Unstake, o.gauge, o.tokenId));
    if (!r.ok) return { ok: false, wait: r.name && WAIT_REASONS[r.name] ? WAIT_REASONS[r.name] : null, note: r.name ?? r.message };
  }
  try {
    const before0 = await bal(t0), before1 = await bal(t1);
    const hubBefore = hub === t0 ? before0 : hub === t1 ? before1 : await bal(hub);
    const swap = async (tokenIn: string, tokenOut: string, amountIn: bigint) => {
      if (amountIn <= 0n) return true;
      const params = await kyberSwap(o.chainId, o.wallet, tokenIn, tokenOut, amountIn);
      return !!params && (await send(V6.swapAdapter, params)).ok;
    };
    // 1. All rewards into the hub (unless the rewards are the hub).
    const rewardGain = (await bal(reward)) - rewardBefore;
    if (hub !== reward && !(await swap(reward, hub, rewardGain > 0n ? rewardGain : 0n))) {
      return { ok: false, note: "The reward swap was refused; it is retried later." };
    }
    // 2. From what the rewards brought in, each pair token that is not the hub gets its share.
    const hubGain = (await bal(hub)) - hubBefore;
    for (const t of [t0, t1].filter((x) => x !== hub)) {
      if (!(await swap(hub, t, (hubGain * BigInt(Math.round(share[t] * 10_000))) / 10_000n))) {
        return { ok: false, note: "A swap into the pair was refused; it is retried later." };
      }
    }
    // 3. Add exactly what the rewards became.
    const a0 = (await bal(t0)) - before0, a1 = (await bal(t1)) - before1;
    const deadline = BigInt(Math.floor(Date.now() / 1000) + 15 * 60);
    const added = await send(o.adapter, compoundParams(o.pm, o.tokenId, a0 > 0n ? a0 : 0n, a1 > 0n ? a1 : 0n, deadline));
    return added.ok ? { ok: true } : { ok: false, note: added.name ?? added.message };
  } finally {
    await send(stakeAdapter, gaugeParams(Action.Stake, o.gauge, o.tokenId)).catch(() => null);
  }
}

/** What an action cost, for its alert: a free trial action, or BTB. */
function paidText(paid: { btb: number; freeLeft: number } | null, cost: number): string {
  if (paid && paid.btb === 0) return `Free (${paid.freeLeft} free action${paid.freeLeft === 1 ? "" : "s"} left).`;
  return `${(paid?.btb ?? cost).toLocaleString("en-US")} BTB used.`;
}

async function push(ctx: ActionCtx, address: string, label: string, kind: string, title: string, message: string) {
  await ctx.runMutation(internal.alerts.pushEvent, { address, kind, label, message });
  await ctx.scheduler.runAfter(0, internal.pushActions.sendPush, { address, title, body: message, url: "/portfolio" });
}

/**
 * One scheduled check of one position. Reads it, charges the check, and when
 * it is out of range and the balance can pay, has the agent rebalance it
 * through the owner's V6 wallet (unstaking and restaking when it was staked).
 * Always leaves the row scheduled for its next check, or paused with a reason.
 */
/**
 * Bring a job in line with the chain after the owner staked, unstaked or took the position out. Needs no sign-in:
 * it only records what the chain already shows (the NFT in the auto wallet, staked by it in a gauge our registry
 * trusts, or gone), so no one can use it to change a job, only to refresh it. Replaces the signed follow-ups that a
 * Safe could not finish until its co-owners signed.
 */
export const syncJob = action({
  args: { id: v.id("autoRebalances") },
  handler: async (ctx, { id }): Promise<{ ok: boolean; state?: "held" | "staked" | "gone" | "checking" }> => {
    if (autoMoved()) {
      await ctx.runAction(internal.autoMove.forward, { command: { kind: "sync", id } });
      return { ok: true, state: "checking" };
    }
    await loadLiveRpcs(ctx);
    const job = await ctx.runQuery(internal.autoRebalance.get, { id });
    const client = job ? getChainClient(job.chainId) : null;
    if (!job || !client || job.status === "stopped") return { ok: false };
    const wallet = job.wallet.toLowerCase();
    const tokenId = BigInt(job.tokenId);
    const holder = (await client.readContract({ address: job.positionManager as `0x${string}`, abi: NFT_ABI, functionName: "ownerOf", args: [tokenId] }).catch(() => null))?.toLowerCase();
    // Unreadable or burned (moved to Aero, or rebalanced into a new id): run the job's own check now rather than at its
    // next scheduled time. It follows a rebalance to the new position and closes the job only when nothing replaced it,
    // so asking early is safe without a sign-in. Moves to Aero left old jobs running for a day without this.
    if (!holder) {
      if (job.active) await ctx.scheduler.runAfter(0, internal.autoRebalanceActions.check, { id, gen: job.gen });
      return { ok: true, state: "checking" };
    }
    if (holder === wallet) {
      if (job.gauge) await ctx.runMutation(internal.autoRebalance.learnGauge, { id, gauge: null });
      return { ok: true, state: "held" };
    }
    const trusted = await client.readContract({ address: V6_REGISTRY as `0x${string}`, abi: TARGET_ABI, functionName: "isTarget", args: [holder as `0x${string}`] }).catch(() => false);
    if (trusted && await stakedIn(client, job.chainId, job.positionManager, holder, holder, wallet, tokenId).catch(() => false)) {
      if (job.gauge?.toLowerCase() !== holder) await ctx.runMutation(internal.autoRebalance.learnGauge, { id, gauge: holder });
      return { ok: true, state: "staked" };
    }
    await ctx.runMutation(internal.autoRebalance.markGone, { id, note: "Taken out of the auto wallet." });
    return { ok: true, state: "gone" };
  },
});

export const check = internalAction({
  args: { id: v.id("autoRebalances"), gen: v.float64(), retry: v.optional(v.boolean()) },
  handler: async (ctx, { id, gen, retry }) => {
    if (autoMoved()) return;
    await loadLiveRpcs(ctx);
    const job = await ctx.runQuery(internal.autoRebalance.get, { id });
    if (!job || !job.active || job.gen !== gen) return;
    const intervalMs = job.intervalMin * 60_000;
    const client = getChainClient(job.chainId);
    const d = deploymentFor(job.chainId, job.positionManager);
    const adapter = adapterFor(job.chainId, job.positionManager);
    if (!client || !d || !adapter) { await ctx.runMutation(internal.autoRebalance.markGone, { id, note: "This position is no longer supported." }); return; }
    const wallet = job.wallet as `0x${string}`;
    const pm = job.positionManager as `0x${string}`;
    const tokenId = BigInt(job.tokenId);

    // Where is the NFT: in the wallet, or staked by the wallet in its gauge?
    let staked = false;
    try {
      const holder = (await client.readContract({ address: pm, abi: NFT_ABI, functionName: "ownerOf", args: [tokenId] })).toLowerCase();
      if (holder !== wallet.toLowerCase()) {
        staked = !!job.gauge && await stakedIn(client, job.chainId, pm, job.gauge, holder, wallet, tokenId);
        // Staked in a gauge the job does not know about yet (the page could not report it, e.g. a Safe that signed
        // later): believe the chain, but only for a gauge our registry trusts, the same check the adapter makes.
        if (!staked && holder !== job.gauge?.toLowerCase()) {
          const trusted = await client.readContract({ address: V6_REGISTRY as `0x${string}`, abi: TARGET_ABI, functionName: "isTarget", args: [holder as `0x${string}`] }).catch(() => false);
          if (trusted && await stakedIn(client, job.chainId, pm, holder, holder, wallet, tokenId).catch(() => false)) {
            await ctx.runMutation(internal.autoRebalance.learnGauge, { id, gauge: holder });
            job.gauge = holder;
            staked = true;
          }
        }
        if (!staked) { await ctx.runMutation(internal.autoRebalance.markGone, { id, note: "The position left the auto wallet." }); return; }
      } else if (job.gauge) {
        // Unstaked outside the app: the NFT is back in the wallet, so forget the gauge.
        await ctx.runMutation(internal.autoRebalance.learnGauge, { id, gauge: null });
        job.gauge = undefined;
      }
    } catch (e) {
      if (revertName(e) != null || (e instanceof BaseError && e.walk((x) => x instanceof ContractFunctionRevertedError))) {
        // Burned: usually by our own rebalance whose new id never got saved. Follow it before giving up. A job is only
        // ever stopped once both ways of finding the new position agree it is gone; a read that fails retries instead
        // (on 2026-10-13 a refused log search right after a rebalance stopped a job whose position was safely staked).
        const since = (job.lastCheckedAt ?? job.nextCheckAt - intervalMs) - 30 * 60_000;
        let hops: Awaited<ReturnType<typeof successorsOf>>;
        try { hops = await successorsOf(client, pm, wallet, tokenId, since); }
        catch {
          await ctx.runMutation(internal.autoRebalance.recordFailure, { id, gen, note: "Could not trace the position after a change; retrying.", max: MAX_FAILURES, nextInMs: RETRY_MS });
          return;
        }
        if (hops?.length) {
          for (const h of hops) {
            if (h.byAgent) await ctx.runMutation(internal.autoRebalance.recordRebalance, { id, newTokenId: h.tokenId.toString(), staked: !!job.gauge });
            else await ctx.runMutation(internal.autoRebalance.followPosition, { id, tokenId: h.tokenId.toString() });
          }
          // The next check reads where the new position is (wallet or gauge) and carries on from there.
          const after = await ctx.runQuery(internal.autoRebalance.get, { id });
          if (after?.active) await ctx.runMutation(internal.autoRebalance.settle, { id, gen: after.gen, status: "watching", nextInMs: 5_000 });
          return;
        }
        // No burn in the logs (a fresh rebalance a lagging RPC has not indexed yet): look at what the wallet holds.
        let replacement: bigint | null;
        try {
          const taken = new Set(await ctx.runQuery(internal.autoRebalance.trackedIds, { address: job.address, chainId: job.chainId, positionManager: job.positionManager, except: id }));
          replacement = await replacementFor(client, d, wallet, pm, job, taken);
        } catch {
          await ctx.runMutation(internal.autoRebalance.recordFailure, { id, gen, note: "Could not trace the position after a change; retrying.", max: MAX_FAILURES, nextInMs: RETRY_MS });
          return;
        }
        if (replacement != null) {
          await ctx.runMutation(internal.autoRebalance.followPosition, { id, tokenId: replacement.toString() });
          const after = await ctx.runQuery(internal.autoRebalance.get, { id });
          if (after?.active) await ctx.runMutation(internal.autoRebalance.settle, { id, gen: after.gen, status: "watching", nextInMs: 5_000 });
          return;
        }
        await ctx.runMutation(internal.autoRebalance.markGone, { id, note: "The position no longer exists." });
        return;
      }
      await ctx.runMutation(internal.autoRebalance.recordFailure, { id, gen, note: "Could not read the position; retrying.", max: MAX_FAILURES, nextInMs: RETRY_MS });
      return;
    }

    // A killed gauge pays nothing and keeps the fees: leave it, and keep the position unstaked from here on.
    if (staked && job.gauge && await gaugeDead(client, job.gauge as `0x${string}`)) {
      if (await leaveDeadGauge(ctx, client, { ...job, _id: id })) { job.gauge = undefined; staked = false; }
    }

    let inRange: boolean;
    let besidePrice = false;
    let position: LiquidityPosition | null = null;
    try {
      const [pos] = await fetchV3Positions(client, wallet, d, [tokenId]);
      if (!pos) { await ctx.runMutation(internal.autoRebalance.markGone, { id, note: "The position is empty." }); return; }
      inRange = pos.inRange;
      position = pos;
      // A one-sided position already right beside the price (a single-sided
      // add waiting to be filled) would be re-minted in the same place: moving
      // it would cost a rebalance and change nothing.
      const spacing = pos.tickSpacing ?? d.tickSpacings[pos.fee];
      if (!inRange && spacing) {
        besidePrice = pos.currentTick < pos.tickLower
          ? pos.tickLower - pos.currentTick <= spacing
          : pos.currentTick - pos.tickUpper < spacing;
      }
    } catch {
      await ctx.runMutation(internal.autoRebalance.recordFailure, { id, gen, note: "Could not read the position; retrying.", max: MAX_FAILURES, nextInMs: RETRY_MS });
      return;
    }

    // The batch checker reads the pool's price directly; learn the pool once.
    const pool = job.pool ? undefined : await poolAddressOf(client, d, position!.token0, position!.token1, d.slipstream ? position!.tickSpacing ?? position!.fee : position!.fee).catch(() => undefined);
    // Paid only now that the read succeeded, and never twice for one check.
    const charged = await ctx.runMutation(internal.autoRebalance.recordCheck, { id, gen, inRange, charge: !retry, snapshot: packPosition(position), staked, pool });
    if (!charged.ok) {
      if (charged.broke) await push(ctx, job.address, job.label, "auto", "Auto-rebalance paused", `${job.label}: auto-rebalance paused, your BTB balance ran out.`);
      return;
    }
    // Alandale pays its CL rewards (LUTE) by signed claim to whichever wallet holds the position: collect them for
    // the owner every few hours. Never blocks the rebalance or compound below.
    if (d.algebra && Date.now() - (job.lastRewardClaimAt ?? 0) >= REWARD_CLAIM_EVERY_MS) {
      await ctx.runMutation(internal.autoRebalance.markRewardClaim, { id });
      const got = await claimAlgebraRewards(client, job.chainId, wallet, adapter).catch(() => 0n);
      if (got > 0n) await push(ctx, job.address, job.label, "auto", "LUTE rewards claimed", `${job.label}: ${(Number(got) / 1e18).toFixed(2)} LUTE in Alandale rewards was claimed and sent to your wallet.`);
    }

    if (inRange) {
      // Auto-compound: an in-range, unstaked position whose fees are worth
      // several times the compound price. Staked positions earn gauge
      // rewards, not fees, so there is nothing to put back.
      const reward = rewardFor(job.chainId, pm);
      const farm = isFarmManager(job.chainId, pm);
      const rewardsDue = job.compound && !!job.gauge && !!reward && position && (REWARD_COMPOUND_CHAINS as readonly number[]).includes(job.chainId)
        && Date.now() - (job.lastCompoundedAt ?? 0) >= COMPOUND_COOLDOWN_MS;
      if (rewardsDue && position && reward) {
        // Staked: value the rewards waiting in the gauge or farm plus any already in the wallet.
        const cost = compoundBtb(job.chainId);
        const [earned, held, aeroUsd] = await Promise.all([
          !staked ? Promise.resolve(0n)
            : farm ? client.readContract({ address: job.gauge as `0x${string}`, abi: FARM_PENDING_ABI, functionName: "pendingReward", args: [tokenId] }).catch(() => 0n)
            : pm.toLowerCase() === AERO_PM
              ? client.readContract({ address: job.gauge as `0x${string}`, abi: AERO_EARNED_ABI, functionName: "earned", args: [wallet, [tokenId]] }).catch(() => 0n)
              : client.readContract({ address: job.gauge as `0x${string}`, abi: GAUGE_EARNED_ABI, functionName: "earned", args: [wallet, tokenId] }).catch(() => 0n),
          client.readContract({ address: reward.address as `0x${string}`, abi: ERC20_ABI, functionName: "balanceOf", args: [wallet] }).catch(() => 0n),
          usdOf(job.chainId, reward.address, client),
        ]);
        const value = aeroUsd == null ? null : Number(earned + held) / 1e18 * aeroUsd;
        if (value != null && value >= compoundMinUsd(job.chainId)
          && (await ctx.runQuery(internal.autoRebalance.canPay, { address: job.address, cost }))
          && (await ctx.runMutation(internal.autoRebalance.acquireLock, { chainId: job.chainId, ms: 8 * 60_000 }))) {
          try {
            const done = await compoundRewards(client, d, { chainId: job.chainId, wallet, pm, adapter, tokenId, p: position, gauge: job.gauge as `0x${string}`, stakedNow: staked });
            if (done.ok) {
              const paid = await ctx.runMutation(internal.autoRebalance.recordCompound, { id });
              await push(ctx, job.address, job.label, "auto", "Rewards compounded", `${job.label}: about $${value.toFixed(2)} of ${reward.symbol} was sold into the position and it is staked again. ${paidText(paid, cost)}`);
            }
          } catch { /* retried at a later check; nothing is charged */ }
          finally { await ctx.runMutation(internal.autoRebalance.releaseLock, { chainId: job.chainId }); }
        }
      } else if (job.compound && !staked && position && Date.now() - (job.lastCompoundedAt ?? 0) >= COMPOUND_COOLDOWN_MS) {
        const value = await feesUsd(job.chainId, position).catch(() => null);
        const cost = compoundBtb(job.chainId);
        if (value != null && value >= compoundMinUsd(job.chainId)
          && (await ctx.runQuery(internal.autoRebalance.canPay, { address: job.address, cost }))
          && (await ctx.runMutation(internal.autoRebalance.acquireLock, { chainId: job.chainId, ms: 5 * 60_000 }))) {
          try {
            const done = await compoundFees(client, d, { chainId: job.chainId, wallet, pm, adapter, tokenId, p: position });
            if (done.ok) {
              const paid = await ctx.runMutation(internal.autoRebalance.recordCompound, { id });
              await push(ctx, job.address, job.label, "auto", "Fees compounded", `${job.label}: about $${value.toFixed(2)} of fees went back into the position. ${paidText(paid, cost)}`);
            }
          } catch { /* retried at a later check; nothing is charged */ }
          finally { await ctx.runMutation(internal.autoRebalance.releaseLock, { chainId: job.chainId }); }
        }
      }
      const after = await ctx.runQuery(internal.autoRebalance.get, { id });
      if (after?.active) await ctx.runMutation(internal.autoRebalance.settle, { id, gen: after.gen, status: "watching", nextInMs: intervalMs });
      return;
    }
    if (besidePrice) {
      await ctx.runMutation(internal.autoRebalance.settle, {
        id, gen, status: "watching", note: "Right next to the price, waiting for it to reach the range. Nothing to move.", nextInMs: intervalMs,
      });
      return;
    }

    // Out of range. The rebalance checks the pool's average price over the
    // TWAP window; a pool without that history would fail it after the unstake,
    // so check first and leave the position staked and untouched.
    if (position) {
      const pool = await poolAddressOf(client, d, position.token0, position.token1, d.slipstream ? position.tickSpacing ?? position.fee : position.fee);
      const history = await hasPriceHistory(client, pool, lpConfig(job.chainId).twapWindow, !!d.algebra);
      if (history === "unknown") {
        await ctx.runMutation(internal.autoRebalance.recordFailure, { id, gen, note: "Out of range. Could not read the pool's price history; retrying.", max: MAX_FAILURES, nextInMs: RETRY_MS });
        return;
      }
      if (history === "short") {
        // A V3 style pool keeps only as many price observations as it was asked to. Anyone may grow that buffer, and
        // it costs cents on the chains auto-rebalance runs on, so the agent grows it once and waits for history to build.
        const grown = !d.algebra && await growObservations(client, job.chainId, pool);
        const note = grown
          ? "Out of range. This pool kept too little price history; BTB extended it and will rebalance once 10 minutes are recorded."
          : "Out of range. This pool does not record enough price history to rebalance safely, so it is left as it is.";
        if (job.note !== note && !grown) await push(ctx, job.address, job.label, "auto", "Cannot rebalance this pool", `${job.label}: ${note}`);
        await ctx.runMutation(internal.autoRebalance.settle, { id, gen, status: "waiting", note, nextInMs: grown ? Math.min(intervalMs, 5 * 60_000) : intervalMs });
        return;
      }
      // A pool whose price was pushed to the edge of the price scale, or with no liquidity at its current price, has no
      // real price to move next to: someone swapped one side out (seen 2026-10-30 on Giga WETH/USDG 0.005%, at tick
      // -887272 while the 0.01% and 0.05% pools traded normally). The rebalance reverts there, and should: re-minting at
      // that price would be nonsense. Wait for the pool to recover instead, without counting a failure.
      const activeLiquidity = await client.readContract({ address: pool, abi: POOL_LIQUIDITY_ABI, functionName: "liquidity" }).catch(() => null);
      const atEdge = Math.abs(position.currentTick) >= EDGE_TICK;
      if (atEdge || activeLiquidity === 0n) {
        const note = atEdge
          ? "Out of range, but this pool's price was pushed to the very edge (one side was swapped out). Your position is safe and untouched; BTB waits for the pool to recover instead of moving next to a broken price."
          : "Out of range, but this pool has no liquidity at its current price, so it has no real price to move next to. Your position is safe and untouched; BTB checks again later.";
        if (job.note !== note) await push(ctx, job.address, job.label, "auto", "Pool price is broken", `${job.label}: ${note}`);
        await ctx.runMutation(internal.autoRebalance.settle, { id, gen, status: "waiting", note, nextInMs: intervalMs });
        return;
      }
    }

    // Only rebalance when the balance can pay for it.
    const cost = rebalanceBtb(job.chainId);
    if (!(await ctx.runQuery(internal.autoRebalance.canPay, { address: job.address, cost }))) {
      const note = `Out of range. A rebalance needs ${cost.toLocaleString("en-US")} BTB; top up to let it run.`;
      if (job.status !== "short") await push(ctx, job.address, job.label, "auto", "Top up to rebalance", `${job.label} is out of range. ${note}`);
      await ctx.runMutation(internal.autoRebalance.settle, { id, gen, status: "short", note, nextInMs: intervalMs });
      return;
    }

    if (!(await ctx.runMutation(internal.autoRebalance.acquireLock, { chainId: job.chainId, ms: 5 * 60_000 }))) {
      // Another rebalance on this chain is sending; try again shortly without charging again.
      await ctx.runMutation(internal.autoRebalance.settle, { id, gen, status: job.status, note: job.note ?? undefined, nextInMs: 45_000, retry: true });
      return;
    }
    let result: Awaited<ReturnType<typeof execute>>;
    try {
      result = await execute(client, {
        chainId: job.chainId, wallet, pm, adapter, tokenId, stakedNow: staked,
        gauge: job.gauge as `0x${string}` | undefined,
        token0: position?.token0 ?? "", token1: position?.token1 ?? "", compound: !!job.compound,
      });
    } catch (e) {
      const text = e instanceof Error ? e.message : String(e);
      const note = /insufficient funds/i.test(text) ? "The BTB agent is waiting for gas; retrying." : "A rebalance transaction failed; retrying.";
      await ctx.runMutation(internal.autoRebalance.recordFailure, { id, gen, note, max: MAX_FAILURES, nextInMs: RETRY_MS });
      return;
    } finally {
      await ctx.runMutation(internal.autoRebalance.releaseLock, { chainId: job.chainId });
    }

    if (result.newTokenId != null) {
      const paid = await ctx.runMutation(internal.autoRebalance.recordRebalance, { id, newTokenId: result.newTokenId.toString(), staked: result.staked });
      const tail = job.gauge && !result.staked ? " It is not staked right now; the gauge refused it." : "";
      await push(ctx, job.address, job.label, "auto", "Rebalanced", `${job.label} was out of range and has been moved next to the price. ${paidText(paid, cost)}${tail}`);
      const after = await ctx.runQuery(internal.autoRebalance.get, { id });
      if (after?.active) await ctx.runMutation(internal.autoRebalance.settle, { id, gen: after.gen, status: "watching", nextInMs: intervalMs });
      return;
    }
    if (result.wait) {
      await ctx.runMutation(internal.autoRebalance.settle, { id, gen, status: "waiting", note: result.wait, nextInMs: Math.min(intervalMs, 15 * 60_000) });
      return;
    }
    if (result.error === "DailyLimitReached") {
      // The wallet's own cap on agent actions per day (UTC). Checking again before it resets would only cost
      // checks, so the next one is just after midnight UTC.
      const untilReset = 86_400_000 - (Date.now() % 86_400_000) + 60_000;
      const note = "Out of range, but the agent used today's action limit in your auto wallet. It continues after midnight UTC, or raise the limit below.";
      if (job.note !== note) await push(ctx, job.address, job.label, "auto", "Daily agent limit reached", `${job.label}: ${note}`);
      await ctx.runMutation(internal.autoRebalance.settle, { id, gen, status: "waiting", note, nextInMs: untilReset });
      return;
    }
    const why = result.error ?? "unknown";
    const failed = await ctx.runMutation(internal.autoRebalance.recordFailure, { id, gen, note: `Rebalance refused (${why}); retrying.`, max: MAX_FAILURES, nextInMs: RETRY_MS });
    if (failed.paused) await push(ctx, job.address, job.label, "auto", "Auto-rebalance paused", `${job.label}: auto-rebalance paused after repeated failures. Nothing was charged for them.`);
  },
});

// ── Enabling, from the app ──────────────────────────────────────────────────

type Result = { ok: true; id: Id<"autoRebalances"> } | { ok: false; reason: string };

/**
 * Start auto-rebalancing a position the owner has moved into their V6
 * wallet. The session proves the owner; the chain proves the rest: the wallet
 * is the owner's, the BTB agent is allowed in it, the adapter is enabled, and
 * the position sits in the wallet or in the wallet's gauge stake.
 */
type EnableArgs = { chainId: number; positionManager: string; tokenId: string; gauge?: string; intervalMin: number };

/** Everything that must be true on chain before a job runs: the owner's auto wallet holds (or has staked) the
 * position, the agent is allowed, and the DEX adapter is on. Returns the wallet, or why not. */
async function verifyOnChain(owner: string, a: EnableArgs): Promise<{ ok: true; wallet: string } | { ok: false; reason: string }> {
    if (!(CHECK_INTERVALS as readonly number[]).includes(a.intervalMin)) return { ok: false, reason: "Pick one of the listed intervals." };
    const adapter = adapterFor(a.chainId, a.positionManager);
    const client = getChainClient(a.chainId);
    if (!adapter || !client || !isAddress(a.positionManager)) return { ok: false, reason: "Auto-rebalance does not support this position yet." };
    if (a.gauge && !isAddress(a.gauge)) return { ok: false, reason: "Invalid gauge." };
    const pm = a.positionManager as `0x${string}`;
    const tokenId = BigInt(a.tokenId);

    // The wallet, its settings and the move were often made seconds ago: ask several RPCs, and the first that already
    // shows each new state wins (a node can lag behind, never run ahead).
    const fresh = [client, ...freshClients(a.chainId, 3)];
    const wallet = (await firstGood(fresh, (c) => c.readContract({ address: V6.factory, abi: FACTORY_ABI, functionName: "accountOf", args: [owner as `0x${string}`] }), (w) => !/^0x0{40}$/.test(w))).toLowerCase();
    if (/^0x0{40}$/.test(wallet)) return { ok: false, reason: "Your auto wallet is not created on this chain yet." };
    const [agentUntil, adapterHash, holder] = await Promise.all([
      firstGood(fresh, (c) => c.readContract({ address: wallet as `0x${string}`, abi: WALLET_ABI, functionName: "agentExpiry", args: [REBALANCE_AGENT as `0x${string}`] }), (t) => Number(t) * 1000 > Date.now()),
      firstGood(fresh, (c) => c.readContract({ address: wallet as `0x${string}`, abi: WALLET_ABI, functionName: "adapterCodeHash", args: [adapter] }), (h) => !/^0x0{64}$/.test(h)),
      firstGood(fresh, (c) => c.readContract({ address: pm, abi: NFT_ABI, functionName: "ownerOf", args: [tokenId] }).catch(() => null), (o) => o?.toLowerCase() === wallet).catch(() => null),
    ]);
    if (Number(agentUntil) * 1000 < Date.now() + 24 * 60 * 60_000) return { ok: false, reason: "The BTB agent is not allowed in your auto wallet." };
    if (/^0x0{64}$/.test(adapterHash)) return { ok: false, reason: "This DEX is not turned on in your auto wallet." };
    const held = holder?.toLowerCase() === wallet;
    const stakedHere = !!a.gauge && !!holder && await stakedIn(client, a.chainId, pm, a.gauge, holder, wallet, tokenId).catch(() => false);
    if (!held && !stakedHere) return { ok: false, reason: "The position is not in your auto wallet yet." };

    return { ok: true, wallet };
}

export const enable = action({
  args: {
    sessionToken: v.string(), chainId: v.float64(), positionManager: v.string(), tokenId: v.string(),
    label: v.string(), gauge: v.optional(v.string()), intervalMin: v.float64(), compound: v.optional(v.boolean()),
  },
  handler: async (ctx, a): Promise<Result> => {
    await loadLiveRpcs(ctx);
    const owner = await ctx.runQuery(internal.sessions.walletFor, { token: a.sessionToken });
    if (!owner) return { ok: false, reason: "Your sign-in expired. Sign in again." };
    const v = await verifyOnChain(owner, a);
    if (!v.ok) return v;
    const id = await ctx.runMutation(internal.autoRebalance.upsertVerified, {
      address: owner, wallet: v.wallet, chainId: a.chainId, positionManager: a.positionManager as `0x${string}`, tokenId: a.tokenId,
      label: a.label.slice(0, 80), gauge: a.gauge, intervalMin: a.intervalMin, compound: a.compound,
    });
    return { ok: true, id };
  },
});

/**
 * Whether `txHash` is the transaction that put this position into the auto wallet on the owner's behalf. Anyone can
 * mint a position on a real position manager straight into someone's auto wallet (the manager is approved), so a
 * signature-free start must not let a stranger make the agent run, and bill, a junk position. The page passes the
 * transaction it just sent (the move in, or a mint by the wallet); its receipt, read from the chain, must show this NFT
 * arriving in the wallet from the owner, or minted there while the wallet itself was acting (its own action). No
 * history index is involved: a stranger cannot produce such a receipt.
 */
/** True when the move was the owner's; "pending" when no RPC has the receipt yet (worth asking again, not a refusal). */
async function movedInByOwner(clients: PublicClient[], txHash: string | undefined, pm: `0x${string}`, tokenId: bigint, wallet: string, owner: string): Promise<boolean | "pending"> {
  if (!txHash || !/^0x[0-9a-fA-F]{64}$/.test(txHash)) return false;
  const receipt = await receiptAnywhere(clients, txHash as `0x${string}`);
  if (!receipt) return "pending";
  if (receipt.status !== "success") return false;
  const w = wallet.toLowerCase();
  const into = parseEventLogs({ abi: NFT_ABI, eventName: "Transfer", logs: receipt.logs })
    .filter((l) => l.address.toLowerCase() === pm.toLowerCase() && l.args.tokenId === tokenId && l.args.to.toLowerCase() === w);
  const last = into[into.length - 1];
  if (!last) return false;
  if (last.args.from.toLowerCase() === owner.toLowerCase()) return true;
  return /^0x0{40}$/.test(last.args.from) && receipt.logs.some((l) => l.address.toLowerCase() === w);
}

/**
 * Start auto-rebalance on a position just moved into its auto wallet, with no signature. The move itself was
 * the owner's signed transaction, and every fact is read from chain here, so the owner's address alone is
 * enough. Create only: an existing job (paused, a different interval) can only be changed with a session.
 */
export const enableNew = action({
  args: {
    owner: v.string(), chainId: v.float64(), positionManager: v.string(), tokenId: v.string(),
    label: v.string(), gauge: v.optional(v.string()), intervalMin: v.float64(), compound: v.optional(v.boolean()),
    /** The transactions the action sent (the move in, or a mint through the wallet): the proof it was the owner. */
    txHashes: v.optional(v.array(v.string())),
  },
  handler: async (ctx, a): Promise<Result> => {
    await loadLiveRpcs(ctx);
    if (!isAddress(a.owner)) return { ok: false, reason: "Invalid wallet address." };
    const v = await verifyOnChain(a.owner.toLowerCase(), a);
    if (!v.ok) return v;
    const client = getChainClient(a.chainId);
    // TEMPORARY: the app released before this check sends no txHashes. Until the new app is live everywhere, such a
    // request is handled as before; remove this line once it is (every current client sends the hashes).
    let proven = a.txHashes === undefined;
    let pending = false;
    const clients = [...(client ? [client] : []), ...freshClients(a.chainId, 3)];
    for (const h of (a.txHashes ?? []).slice(0, 8)) {
      const r = await movedInByOwner(clients, h, a.positionManager as `0x${string}`, BigInt(a.tokenId), v.wallet, a.owner);
      if (r === true) { proven = true; break; }
      if (r === "pending") pending = true;
    }
    // A receipt no RPC has yet is the chain catching up, not a stranger's move: the app asks again in a moment
    // instead of asking for a signature.
    if (!proven && pending) return { ok: false, reason: "The move is not visible yet." };
    if (!proven) {
      return { ok: false, reason: "This position was not moved in by you. Start it from the app with a signature." };
    }
    const id = await ctx.runMutation(internal.autoRebalance.createIfNew, {
      address: a.owner, wallet: v.wallet, chainId: a.chainId, positionManager: a.positionManager, tokenId: a.tokenId,
      label: a.label.slice(0, 80), gauge: a.gauge, intervalMin: a.intervalMin, compound: a.compound,
    });
    if (id === "busy") return { ok: false, reason: "A rebalance just ran in this auto wallet. Try again in a few minutes." };
    if (!id) return { ok: false, reason: "Auto-rebalance is already set up for this position. Manage it from Portfolio." };
    return { ok: true, id };
  },
});
