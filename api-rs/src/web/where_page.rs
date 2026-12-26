//! The bars of the simulator on a pool's page. `/where` was a page that compared ticked pools; its old addresses open the list.

use super::*;

/// `/where`: two tokens in the address are searched in the list.
pub async fn page(Query(qm): Q) -> Response {
    redirect_perm(&old_link(qm.get("tokens").map(|t| t.trim()).unwrap_or_default()))
}

fn old_link(tokens: &str) -> String {
    if tokens.is_empty() { "/pools".into() } else { format!("/pools?{}", qs(&[("q", tokens.to_string())])) }
}

/// "+$79.40", "-$3.10".
pub(super) fn money(x: f64) -> String {
    format!("{}${}", if x < 0.0 { "-" } else { "+" }, if x.abs() >= 1000.0 { thousands(x.abs().round() as u64) } else { format!("{:.2}", x.abs()) })
}

/// One bar from the zero line, on the scale from `low` to `high`. `color`: "best", "neg" or none.
pub(super) fn bar(n: Option<f64>, (low, high): (f64, f64), label: &str, color: &str, dim: bool, text: &str) -> String {
    let all = (high - low).max(1e-9);
    let zero = (0.0 - low) / all * 100.0;
    let (from, wide) = n.map(|n| if n < 0.0 { ((n - low) / all * 100.0, -n / all * 100.0) } else { (zero, n / all * 100.0) }).unwrap_or((zero, 0.0));
    format!(
        r#"<div class="cb{}">{}<span class="ct">{}{}</span><b>{}</b></div>"#,
        if dim { " dim" } else { "" },
        if label.is_empty() { String::new() } else { format!("<span>{label}</span>") },
        if n.is_some() { format!(r#"<i class="{color}" style="left:{from:.2}%;width:{wide:.2}%"></i>"#) } else { String::new() },
        if low < 0.0 { format!(r#"<u style="left:{zero:.2}%"></u>"#) } else { String::new() },
        if n.is_some() { text } else { r#"<span class="muted">Not measured</span>"# }
    )
}

/// Its few own rules, read by `web.rs` with the rest of the style.
pub const CSS: &str = ".cmpf{margin:16px 0 12px}.cmpf .tb-q{flex:0 0 112px;min-width:0;color:var(--text);font-weight:600}.cmpf .tb-q input{font-weight:600}
main .cmp{padding:24px}.cmp>h2{font-size:var(--t-title);letter-spacing:var(--tight)}.cmp>p{margin:6px 0 0;font-size:var(--t-sub)}.cmp ol{list-style:none;margin:12px 0 0;padding:0}
.cmp li{display:grid;grid-template-columns:minmax(190px,240px) minmax(0,1fr) 56px 36px;column-gap:16px;align-items:center;padding:16px 0}
.cw{grid-row:1/3;align-self:start;display:flex;align-items:center;gap:12px;min-width:0;color:var(--text)}.cw b,.cw i{display:block;overflow-wrap:anywhere}.cw i{font-style:normal;font-size:var(--t-foot);color:var(--mute)}
.cl{display:inline-flex;flex:none}.cl .mi{width:28px;height:28px;border:2px solid var(--card);background:var(--card2)}.cl .mi+.mi{margin-left:-10px}
.cb{display:flex;align-items:center;gap:12px}.cb+.cb{margin-top:6px}.cb>span:first-child:not(.ct){flex:0 0 48px;font-size:var(--t-foot);color:var(--mute)}
.ct{position:relative;flex:1;height:24px}.ct i{position:absolute;top:0;bottom:0;min-width:3px;border-radius:4px;background:var(--mute)}.ct i.best{background:var(--green)}.ct i.neg{background:var(--red)}.ct u{position:absolute;top:-4px;bottom:-4px;width:1px;background:var(--line2)}
.cb>b{flex:0 0 104px;text-align:right;font-size:var(--t-title3);font-variant-numeric:tabular-nums}.cb>b .muted{font-size:var(--t-foot);font-weight:400}.cb+.cb .ct{height:10px}.cb+.cb>b{font-size:var(--t-sub);font-weight:400;color:var(--mute)}.cb.dim i{opacity:.5}
.cx{display:inline-flex;align-items:center;justify-content:center;width:36px;height:36px;color:var(--mute);border-radius:50%}.cx:hover{color:var(--text);background:var(--card2)}.cx svg{width:14px;height:14px}
.cx{grid-column:4}.ca{grid-column:3;grid-row:1;height:32px;padding:0 14px;font-size:var(--t-foot)}.cf{grid-column:2;display:flex;flex-wrap:wrap;gap:2px 16px;margin-top:4px;font-size:var(--t-foot);color:var(--mute)}.cf .warn{color:var(--amber)}
.cgo [hidden]{display:none}.cgo{display:flex;flex-wrap:wrap;gap:8px;margin:12px 0 4px}
@media (max-width:640px){.cmpf .tb-q{flex-basis:92px;padding:0 10px}.cmpf .tb-l{gap:6px}main .cmp{padding:16px var(--pad) 8px}.cmp>h2{font-size:var(--t-title2)}.cmp li{grid-template-columns:minmax(0,1fr) auto 44px;column-gap:0;padding:12px 0}.cw{grid-column:1;grid-row:1}.cx{grid-column:3;grid-row:1;width:44px;height:44px;margin-right:-12px}.ca{grid-column:2;height:36px}.cbs{grid-column:1/-1;grid-row:2;margin-top:6px}.cf{grid-column:1/-1;margin-top:6px}.cb>b{flex-basis:92px}.cgo .btn{flex:1 1 auto;height:44px}}";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_addresses_open_the_list() {
        assert_eq!(old_link(""), "/pools");
        assert_eq!(old_link("ETH-USDC"), "/pools?q=ETH-USDC");
    }

    #[test]
    fn a_loss_is_left_of_the_zero_line() {
        let h = bar(Some(-1.0), (-1.0, 3.0), "", "neg", false, &money(-1.0));
        assert!(h.contains(r#"class="neg" style="left:0.00%;width:25.00%""#) && h.contains("-$1.00"), "{h}");
        assert!(bar(None, (0.0, 1.0), "", "", false, "").contains("Not measured"));
    }
}
