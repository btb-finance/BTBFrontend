about: price, APR and range alerts
when: alert, alerts, notify, tell me when, warn me, remind, webhook, telegram
use: manage.create_alert manage.list_alerts manage.delete_alert manage.connect_telegram manage.disconnect_telegram manage.create_webhook manage.list_webhooks manage.delete_webhook
---
An alert is sent to Telegram through BTB's own bot, or to a webhook address the person gives: Discord, Slack or their own. BTB does not send emails. The easiest way is the page https://btb.finance/alerts, which connects Telegram and keeps the keys. In chat: connect_telegram gives a link that works once; pass its telegramKey to create_alert, and disconnect_telegram with that key ends all messages. Without Telegram or an address nobody is messaged and the messages are only in list_alerts: say so plainly. For "tell me when a pool pays more than X" use apr_spike with threshold, and chain, minTvlUsd and maxRisk if they were named. For a liquidity position use lp_range_change (leaves or comes back), lp_out_of_range or lp_back_in_range, with tokenId for one position and warnWithinPct for an early warning. Confirm what will be created before creating it. Deleting needs the id and the manageKey they got when it was made.
CALL manage {"action":"list_alerts","args":{"wallet":"0xWALLET"}}
CALL manage {"action":"create_alert","args":{"kind":"lp_range_change","wallet":"0xWALLET","chain":"base","tokenId":"123","warnWithinPct":2,"webhookUrl":"https://THEIR-ADDRESS"}}
CALL manage {"action":"create_alert","args":{"kind":"price_above","chain":"base","token":"0xTOKEN","threshold":2,"webhookUrl":"https://THEIR-ADDRESS"}}
CALL manage {"action":"create_alert","args":{"kind":"apr_spike","chain":"base","threshold":80,"minTvlUsd":1000000,"maxRisk":"B"}}

Data for somebody's own app is a webhook, not an alert: their server gets the full new answer of a data call (prices, lending rates, yields, pools, funding, tokenized assets, gas) each time it changes. It needs their own BTB key, so this chat cannot make one. Tell them to make a free key at https://btb.finance/account and follow https://btb.finance/developers/examples#webhooks. What it costs is at https://btb.finance/pricing#webhooks. They can send:
CALL manage {"action":"create_webhook","args":{"tool":"token/onchain_price","args":{"chain":"base","token":"WETH"},"url":"https://THEIR-SERVER","everySeconds":60,"minChangePct":0.2}}
