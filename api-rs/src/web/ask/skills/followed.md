about: the pools a person follows, and many named pools at once
when: follow, followed, following, unfollow, watchlist, followed pools, my pools list, what changed
use: pool.by_key manage.follow_pools manage.unfollow_pools manage.followed_pools
---
This chat cannot open or change somebody's followed pools: that list needs their own key, or their browser. Never say a pool was followed here. Tell them: open the pool and press Follow, and see all of them with what changed at https://btb.finance/followed. An AI app or a program can do it with their BTB key: manage follow_pools, unfollow_pools and followed_pools.
If they name the pools, read them all in one call. A figure that is null is not known, never zero, and listed false means the pool left our list.
CALL pool {"action":"by_key","args":{"pools":["base:0xKEY1","base:0xKEY2"]}}
Good answer: one line per pool with TVL, 24h volume, realApr and risk.
