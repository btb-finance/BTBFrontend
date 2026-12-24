about: price, APR and range alerts
when: alert, alerts, notify, tell me when, warn me, remind, webhook
use: manage.create_alert manage.list_alerts manage.delete_alert
---
An alert is sent to a webhook address the person gives: Discord, Slack, a Telegram bot, or their own. BTB does not send emails. Without an address nobody is messaged and the messages are only in list_alerts: say so plainly. For a liquidity position use lp_range_change (leaves or comes back), lp_out_of_range or lp_back_in_range, with tokenId for one position and warnWithinPct for an early warning. Confirm what will be created before creating it. Deleting needs the id and the manageKey they got when it was made.
CALL manage {"action":"list_alerts","args":{"wallet":"0xWALLET"}}
CALL manage {"action":"create_alert","args":{"kind":"lp_range_change","wallet":"0xWALLET","chain":"base","tokenId":"123","warnWithinPct":2,"webhookUrl":"https://THEIR-ADDRESS"}}
CALL manage {"action":"create_alert","args":{"kind":"price_above","chain":"base","token":"0xTOKEN","threshold":2,"webhookUrl":"https://THEIR-ADDRESS"}}
