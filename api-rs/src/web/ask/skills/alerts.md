about: price, APR and range alerts
when: alert, alerts, notify, tell me when, warn me, remind, webhook, telegram
use: manage.create_alert manage.list_alerts manage.delete_alert manage.connect_telegram manage.disconnect_telegram
---
An alert is sent to Telegram through BTB's own bot, or to a webhook address the person gives: Discord, Slack or their own. BTB does not send emails. The easiest way is the page https://btb.finance/alerts, which connects Telegram and keeps the keys. In chat: connect_telegram gives a link that works once; pass its telegramKey to create_alert, and disconnect_telegram with that key ends all messages. Without Telegram or an address nobody is messaged and the messages are only in list_alerts: say so plainly. For "tell me when a pool pays more than X" use apr_spike with threshold, and chain, minTvlUsd and maxRisk if they were named. For a liquidity position use lp_range_change (leaves or comes back), lp_out_of_range or lp_back_in_range, with tokenId for one position and warnWithinPct for an early warning. Confirm what will be created before creating it. Deleting needs the id and the manageKey they got when it was made.
CALL manage {"action":"list_alerts","args":{"wallet":"0xWALLET"}}
CALL manage {"action":"create_alert","args":{"kind":"lp_range_change","wallet":"0xWALLET","chain":"base","tokenId":"123","warnWithinPct":2,"webhookUrl":"https://THEIR-ADDRESS"}}
CALL manage {"action":"create_alert","args":{"kind":"price_above","chain":"base","token":"0xTOKEN","threshold":2,"webhookUrl":"https://THEIR-ADDRESS"}}
CALL manage {"action":"create_alert","args":{"kind":"apr_spike","chain":"base","threshold":80,"minTvlUsd":1000000,"maxRisk":"B"}}
