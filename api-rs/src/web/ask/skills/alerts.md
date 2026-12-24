about: price, APR and range alerts
when: alert, alerts, notify, tell me when, warn me, remind, webhook
use: manage.create_alert manage.list_alerts manage.delete_alert
---
An alert is sent to a webhook address the person gives. Ask for the address if it is missing, and confirm what will be created before creating it. Deleting needs the id and the manageKey they got when it was made.
CALL manage {"action":"list_alerts","args":{"wallet":"0xWALLET"}}
CALL manage {"action":"create_alert","args":{"kind":"price_above","chain":"base","token":"0xTOKEN","threshold":2,"webhookUrl":"https://THEIR-ADDRESS"}}
