/* eslint-disable */
/**
 * Generated `api` utility.
 *
 * THIS CODE IS AUTOMATICALLY GENERATED.
 *
 * To regenerate, run `npx convex dev`.
 * @module
 */

import type * as abis from "../abis.js";
import type * as abisActions from "../abisActions.js";
import type * as adminCredit from "../adminCredit.js";
import type * as aeroAllocator from "../aeroAllocator.js";
import type * as agent from "../agent.js";
import type * as agentChat from "../agentChat.js";
import type * as alertMessages from "../alertMessages.js";
import type * as alerts from "../alerts.js";
import type * as alertsActions from "../alertsActions.js";
import type * as apiGate from "../apiGate.js";
import type * as autoMove from "../autoMove.js";
import type * as autoRebalance from "../autoRebalance.js";
import type * as autoRebalanceActions from "../autoRebalanceActions.js";
import type * as autoRebalanceBatch from "../autoRebalanceBatch.js";
import type * as autoRebalanceConfig from "../autoRebalanceConfig.js";
import type * as balances from "../balances.js";
import type * as cache from "../cache.js";
import type * as cacheFill from "../cacheFill.js";
import type * as checkInActions from "../checkInActions.js";
import type * as cleanup from "../cleanup.js";
import type * as credit from "../credit.js";
import type * as crons from "../crons.js";
import type * as discover from "../discover.js";
import type * as discoverRefresh from "../discoverRefresh.js";
import type * as discoverStore from "../discoverStore.js";
import type * as http from "../http.js";
import type * as liveRpcs from "../liveRpcs.js";
import type * as lpGate from "../lpGate.js";
import type * as poolFacts from "../poolFacts.js";
import type * as prices from "../prices.js";
import type * as profiles from "../profiles.js";
import type * as profilesActions from "../profilesActions.js";
import type * as pushActions from "../pushActions.js";
import type * as queries from "../queries.js";
import type * as questCatalog from "../questCatalog.js";
import type * as quests from "../quests.js";
import type * as rangeYield from "../rangeYield.js";
import type * as rangeYieldActions from "../rangeYieldActions.js";
import type * as rewards from "../rewards.js";
import type * as rewardsExport from "../rewardsExport.js";
import type * as rewardsActions from "../rewardsActions.js";
import type * as rpcHealth from "../rpcHealth.js";
import type * as sessionActions from "../sessionActions.js";
import type * as sessions from "../sessions.js";
import type * as smartLps from "../smartLps.js";
import type * as smartLpsActions from "../smartLpsActions.js";
import type * as sybil from "../sybil.js";
import type * as tokenScan from "../tokenScan.js";
import type * as tokenScanActions from "../tokenScanActions.js";
import type * as tokenScanConfig from "../tokenScanConfig.js";
import type * as tokens from "../tokens.js";
import type * as topUp from "../topUp.js";
import type * as topUpActions from "../topUpActions.js";
import type * as topUpConfig from "../topUpConfig.js";
import type * as users from "../users.js";
import type * as xpActions from "../xpActions.js";
import type * as xpRules from "../xpRules.js";

import type {
  ApiFromModules,
  FilterApi,
  FunctionReference,
} from "convex/server";

declare const fullApi: ApiFromModules<{
  abis: typeof abis;
  abisActions: typeof abisActions;
  adminCredit: typeof adminCredit;
  aeroAllocator: typeof aeroAllocator;
  agent: typeof agent;
  agentChat: typeof agentChat;
  alertMessages: typeof alertMessages;
  alerts: typeof alerts;
  alertsActions: typeof alertsActions;
  apiGate: typeof apiGate;
  autoMove: typeof autoMove;
  autoRebalance: typeof autoRebalance;
  autoRebalanceActions: typeof autoRebalanceActions;
  autoRebalanceBatch: typeof autoRebalanceBatch;
  autoRebalanceConfig: typeof autoRebalanceConfig;
  balances: typeof balances;
  cache: typeof cache;
  cacheFill: typeof cacheFill;
  checkInActions: typeof checkInActions;
  cleanup: typeof cleanup;
  credit: typeof credit;
  crons: typeof crons;
  discover: typeof discover;
  discoverRefresh: typeof discoverRefresh;
  discoverStore: typeof discoverStore;
  http: typeof http;
  liveRpcs: typeof liveRpcs;
  lpGate: typeof lpGate;
  poolFacts: typeof poolFacts;
  prices: typeof prices;
  profiles: typeof profiles;
  profilesActions: typeof profilesActions;
  pushActions: typeof pushActions;
  queries: typeof queries;
  questCatalog: typeof questCatalog;
  quests: typeof quests;
  rangeYield: typeof rangeYield;
  rangeYieldActions: typeof rangeYieldActions;
  rewards: typeof rewards;
  rewardsExport: typeof rewardsExport;
  rewardsActions: typeof rewardsActions;
  rpcHealth: typeof rpcHealth;
  sessionActions: typeof sessionActions;
  sessions: typeof sessions;
  smartLps: typeof smartLps;
  smartLpsActions: typeof smartLpsActions;
  sybil: typeof sybil;
  tokenScan: typeof tokenScan;
  tokenScanActions: typeof tokenScanActions;
  tokenScanConfig: typeof tokenScanConfig;
  tokens: typeof tokens;
  topUp: typeof topUp;
  topUpActions: typeof topUpActions;
  topUpConfig: typeof topUpConfig;
  users: typeof users;
  xpActions: typeof xpActions;
  xpRules: typeof xpRules;
}>;

/**
 * A utility for referencing Convex functions in your app's public API.
 *
 * Usage:
 * ```js
 * const myFunctionReference = api.myModule.myFunction;
 * ```
 */
export declare const api: FilterApi<
  typeof fullApi,
  FunctionReference<any, "public">
>;

/**
 * A utility for referencing Convex functions in your app's internal API.
 *
 * Usage:
 * ```js
 * const myFunctionReference = internal.myModule.myFunction;
 * ```
 */
export declare const internal: FilterApi<
  typeof fullApi,
  FunctionReference<any, "internal">
>;

export declare const components: {};
