//! The sign card: what a build tool made, shown in the chat so it can be signed there. The steps and their dry run come from
//! the tool's own result; signing itself happens in the person's wallet.

use super::*;

pub(super) fn card(tool: &str, out: &Value) -> Option<Value> {
    let link = out["signLink"].as_str()?;
    let txs = out["transactions"].as_array()?;
    if txs.is_empty() {
        return None;
    }
    let steps: Vec<String> = txs.iter().map(|t| t["label"].as_str().unwrap_or("Step").chars().take(90).collect()).collect();
    let q = &out["quote"];
    let title = match (q["amountIn"].as_str(), q["symbolIn"].as_str(), q["amountOut"].as_str(), q["symbolOut"].as_str()) {
        (Some(a), Some(si), Some(b), Some(so)) => format!("Swap {a} {si} for {b} {so}"),
        _ => out["title"].as_str().map(String::from).unwrap_or_else(|| steps.last().cloned().unwrap_or_else(|| labels::step_label(tool))),
    };
    let warnings: Vec<String> = out["warnings"].as_array().into_iter().flatten().filter_map(|w| w.as_str()).take(2).map(String::from).collect();
    Some(json!({ "title": title, "steps": steps, "dry": out["simulation"]["status"].as_str().unwrap_or("none"), "warnings": warnings, "link": link, "chainId": out["chainId"], "preview": out["preview"] }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_result_becomes_a_card() {
        let out = json!({ "signLink": "https://btb.finance/sign/abc", "chainId": 8453,
            "quote": { "amountIn": "1.5", "symbolIn": "USDC", "amountOut": "0.001", "symbolOut": "ETH" },
            "transactions": [{ "label": "Approve exactly 1.5 USDC" }, { "label": "Swap 1.5 USDC" }],
            "simulation": { "status": "passed" }, "warnings": ["Thin pool"] });
        let c = card("build_swap", &out).expect("card");
        assert_eq!(c["title"], "Swap 1.5 USDC for 0.001 ETH");
        assert_eq!(c["steps"].as_array().unwrap().len(), 2);
        assert_eq!(c["dry"], "passed");
        assert_eq!(c["warnings"][0], "Thin pool");
        assert!(card("build_swap", &json!({ "transactions": [] })).is_none());
    }
}
