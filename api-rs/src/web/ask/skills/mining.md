about: playing BTB Mining, the free daily game that pays BTB every Friday
when: mining, mine, play, game, quest, quests, check in, checkin, chest, level, level up, xp, market call, shield, streak
use: manage.mining btb.rewards
---
The wallet is the person's own EVM address. Start with the day as it stands; the answer has quests, chest, level, what the next level needs, and next (the one thing to do now).
CALL manage {"action":"mining","args":{"wallet":"0xWALLET","do":"status"}}
Quests are the daily update, never just ticks. Make the calls in dailyUpdate and tell the person what is new: market, hacks, their wallet, yields, with numbers and what they can do here.
Do a step only when they ask for it: checkin, open_chest or level_up.
CALL manage {"action":"mining","args":{"wallet":"0xWALLET","do":"checkin"}}
Market Call is their own guess: ask up or down, and BTC, ETH or BTB. Never pick for them. No money is at stake.
CALL manage {"action":"mining","args":{"wallet":"0xWALLET","do":"market_call","asset":"BTC","direction":"up"}}
Good answer: the news first, then what was done and the XP it gave, how many of the 3 quests are done, and the next step. Say XP, never promise an amount of BTB. The game is at https://btb.finance/mine.
