/**
 * BTB's own API (Rust, on Flux): the Discover pool snapshot is built there now, in the same shape Convex's
 * `discover.index` served (packed first screen plus one gzip file URL per chain). Convex is only the fallback.
 */
export const BTB_API = (process.env.NEXT_PUBLIC_BTB_API ?? 'https://mcp.btb.finance').replace(/\/$/, '');

export type ApiDiscoverIndex = { top: string; total: number; updatedAt: number | null; chains: { chain: string; count: number; url: string }[] };

/** The pool index from BTB's API, or null on any failure or after `ms`. */
export async function fetchApiIndex(ms = 6_000): Promise<ApiDiscoverIndex | null> {
  try {
    const res = await fetch(`${BTB_API}/api/v1/discover/index`, { signal: AbortSignal.timeout(ms) });
    if (!res.ok) return null;
    const index = (await res.json()) as ApiDiscoverIndex;
    return index?.top && Array.isArray(index.chains) && index.chains.length ? index : null;
  } catch {
    return null;
  }
}
