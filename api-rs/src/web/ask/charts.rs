//! Charts for Ask answers: drawn only when the model explicitly calls `draw_chart` with numbers from tool results.
//!
//! Spec: `{ title, headline, sub, kind: "bars" | "line", points: [{ l, t, h }], zero?, x?: [first, last], csv }`.

use serde_json::{json, Map, Value};

pub(super) const NAME: &str = "draw_chart";

/// Tool definition allowing the model to draw a bar or line chart only when relevant to the user's question.
pub(super) fn tool_def() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": NAME,
            "description": "Draw a bar or line chart in the chat. Call this ONLY when a visual comparison genuinely helps answer what the user asked (e.g. comparing yields, pool fees, or range widths). Always use exact numbers returned by your tools; never invent numbers.",
            "parameters": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Short chart title (e.g. 'USDC supply APY on Base')." },
                    "headline": { "type": "string", "description": "Key takeaway figure (e.g. '8.4% APY' or '$12.4K')." },
                    "sub": { "type": "string", "description": "Short subtitle (e.g. 'across 5 lending markets')." },
                    "kind": { "type": "string", "enum": ["bars", "line"], "description": "Chart type: 'bars' for comparisons (default), 'line' for ordered series." },
                    "items": {
                        "type": "array",
                        "minItems": 2,
                        "maxItems": 10,
                        "items": {
                            "type": "object",
                            "properties": {
                                "label": { "type": "string", "description": "Row or point label." },
                                "value": { "type": "number", "description": "Numeric value used to scale the bar or line." },
                                "text": { "type": "string", "description": "Formatted value label (e.g. '8.4%' or '$1,200')." }
                            },
                            "required": ["label", "value", "text"]
                        }
                    }
                },
                "required": ["title", "headline", "items"]
            }
        }
    })
}

/// Validates and scales a model-authored `draw_chart` call into the frontend chart payload.
pub(super) fn from_args(args: &Map<String, Value>) -> Option<Value> {
    let title = args.get("title").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty())?;
    let headline = args.get("headline").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty())?;
    let sub = args.get("sub").and_then(|v| v.as_str()).map(str::trim).unwrap_or("");
    let kind = match args.get("kind").and_then(|v| v.as_str()) {
        Some("line") => "line",
        _ => "bars",
    };
    let raw = args.get("items").and_then(|v| v.as_array())?;
    let mut rows: Vec<(String, f64, String)> = Vec::new();
    for item in raw.iter().take(10) {
        let l = item.get("label").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty())?;
        let val = item.get("value").and_then(|v| v.as_f64()).filter(|n| n.is_finite())?;
        let t = item.get("text").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty())?;
        rows.push((l.to_string(), val, t.to_string()));
    }
    if rows.len() < 2 {
        return None;
    }
    let csv = std::iter::once("label,value".to_string())
        .chain(rows.iter().map(|(l, _, t)| format!("\"{}\",\"{}\"", l.replace('"', "\"\""), t.replace('"', "\"\""))))
        .collect::<Vec<_>>()
        .join("\n");
    if kind == "line" {
        let min = rows.iter().map(|r| r.1).fold(f64::INFINITY, f64::min);
        let max = rows.iter().map(|r| r.1).fold(f64::NEG_INFINITY, f64::max);
        let span = (max - min).abs().max(1e-9);
        let points: Vec<Value> = rows
            .iter()
            .map(|(l, v, t)| json!({ "l": l, "t": t, "h": (((v - min) / span) * 100.0).clamp(0.0, 100.0).round() }))
            .collect();
        let zero = (min < 0.0 && max > 0.0).then(|| (((0.0 - min) / span) * 100.0).round());
        return Some(json!({
            "kind": "line",
            "title": title,
            "headline": headline,
            "sub": sub,
            "points": points,
            "x": [rows.first().map(|r| r.0.as_str()).unwrap_or(""), rows.last().map(|r| r.0.as_str()).unwrap_or("")],
            "zero": zero,
            "csv": csv,
        }));
    }
    let max = rows.iter().map(|r| r.1.max(0.0)).fold(0.0_f64, f64::max);
    if max <= 0.0 {
        return None;
    }
    let points: Vec<Value> = rows
        .iter()
        .map(|(l, v, t)| json!({ "l": l, "t": t, "h": ((v.max(0.0) / max) * 100.0).clamp(2.0, 100.0).round() }))
        .collect();
    Some(json!({
        "kind": "bars",
        "title": title,
        "headline": headline,
        "sub": sub,
        "points": points,
        "csv": csv,
    }))
}

/// How many rows a tool returned: the longest list in the result, or 1.
pub fn rows_of(out: &Value) -> usize {
    out.as_object().map(|o| o.values().filter_map(|x| x.as_array().map(|a| a.len())).max().unwrap_or(1)).unwrap_or(1).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draw_chart_scales_bars_and_lines() {
        let bars = from_args(
            json!({
                "title": "USDC APY",
                "headline": "8.4% APY",
                "items": [
                    { "label": "Morpho", "value": 8.4, "text": "8.4%" },
                    { "label": "Aave", "value": 4.2, "text": "4.2%" }
                ]
            })
            .as_object()
            .unwrap(),
        )
        .unwrap();
        assert_eq!(bars["kind"], "bars");
        assert_eq!(bars["points"][0]["h"], 100.0);
        assert_eq!(bars["points"][1]["h"], 50.0);

        let line = from_args(
            json!({
                "title": "Net vs hold",
                "headline": "-10%",
                "kind": "line",
                "items": [
                    { "label": "-50%", "value": -10.0, "text": "-10%" },
                    { "label": "0%", "value": 5.0, "text": "+5%" }
                ]
            })
            .as_object()
            .unwrap(),
        )
        .unwrap();
        assert_eq!(line["kind"], "line");
        assert_eq!(line["x"], json!(["-50%", "0%"]));
        assert!(line["zero"].is_number());
    }

    #[test]
    fn rejects_single_item_and_counts_rows() {
        let bad = json!({ "title": "x", "headline": "1", "items": [{ "label": "A", "value": 1.0, "text": "1" }] });
        assert!(from_args(bad.as_object().unwrap()).is_none());
        assert_eq!(rows_of(&json!({ "pools": [1, 2, 3], "x": 1 })), 3);
    }
}
