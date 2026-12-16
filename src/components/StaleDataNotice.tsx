'use client';

import { btb } from './design-tokens';

const LIVE_POOLS_URL = 'https://mcp.btb.finance/pools';

/** Notice on the old Discover pages: their pool data may be out of date; the live list is on the new site. */
export function StaleDataNotice({ isMobile = false }: { isMobile?: boolean }) {
  return (
    <div
      role="note"
      style={{
        display: 'flex',
        alignItems: 'center',
        gap: 10,
        flexWrap: isMobile ? 'wrap' : 'nowrap',
        padding: isMobile ? '10px 13px' : '11px 16px',
        borderRadius: 14,
        border: '1px solid rgba(255,179,107,0.35)',
        background: 'rgba(255,179,107,0.08)',
      }}
    >
      <span style={{ color: btb.amber, fontSize: 12.5, fontWeight: 850, flexShrink: 0 }}>Data may be out of date</span>
      <span style={{ color: btb.textMuted, fontSize: 12, lineHeight: 1.4, flex: 1, minWidth: isMobile ? '100%' : 0 }}>
        Pool numbers on this page might not be updating. See the up to date pools at{' '}
        <a href={LIVE_POOLS_URL} target="_blank" rel="noopener noreferrer" style={{ color: btb.amber, fontWeight: 750, textDecoration: 'underline' }}>
          mcp.btb.finance/pools
        </a>
        .
      </span>
    </div>
  );
}
