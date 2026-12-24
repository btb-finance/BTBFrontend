about: read any contract, explain a transaction, audit a Safe, build any contract call, revoke an approval
when: contract, abi, function, call the, read contract, calldata, decode, explain this transaction, sign link, safe, multisig, owners, threshold, revoke, ens, resolve
use: contract.abi contract.read contract.explain_tx contract.safe_audit contract.resolve_name contract.address_screen build.tx wallet.approvals
---
1. Reading: contract abi with search to find the function, then contract read with its exact signature.
2. "What does this transaction do": contract explain_tx with the sign link, or with chain, to and data.
3. Anything without its own builder: build tx with the address, the function signature and args in order. Amounts are in base units (USDC has 6 decimals, so 1 USDC is "1000000"). Addresses must come from a tool.
4. Revoke: wallet approvals gives revokeTo and the spender; then build tx approve(address,uint256) with "0".
CALL contract {"action":"abi","args":{"chain":"base","address":"0xADDRESS","kind":"read","search":"supply"}}
CALL contract {"action":"read","args":{"chain":"base","address":"0xADDRESS","function":"totalSupply()"}}
CALL contract {"action":"safe_audit","args":{"chain":"ethereum","address":"0xADDRESS"}}
CALL build {"action":"tx","args":{"chain":"base","address":"0xTOKEN","function":"approve(address,uint256)","args":["0xSPENDER","0"],"title":"Revoke approval"}}
Never approve an unlimited amount.
Good answer: in plain words what it does, who gets what, and anything unusual.
