#![allow(dead_code)]
//! Isometric SVG drawings for the site, made in Rust: blocks, document tiles, stacked plates and live towers.
//! Each solid is three flat faces (top bright, left darker, right darkest) on a 30 degree grid: it reads as 3D,
//! weighs a few KB, and costs the browser nothing to draw.

pub const MAGENTA: &str = "#D946EF";
pub const CYAN: &str = "#22D3EE";
pub const BLUE: &str = "#3B82F6";
pub const VIOLET: &str = "#8B8CF8";
pub const GREEN: &str = "#34D399";
pub const ORANGE: &str = "#F59E0B";
pub const WHITE: &str = "#F4F4F6";
pub const RED: &str = "#EF2B33";
pub const PALETTE: [&str; 6] = [MAGENTA, CYAN, BLUE, VIOLET, GREEN, ORANGE];
const INK: &str = "#0B0B0D";
const LINE: &str = "#34343B";
const C: f64 = 0.866_025_4;

fn shade(hex: &str, f: f64) -> String {
    let h = hex.trim_start_matches('#');
    let ch = |i: usize| u8::from_str_radix(h.get(i..i + 2).unwrap_or("80"), 16).unwrap_or(128) as f64;
    format!("#{:02X}{:02X}{:02X}", (ch(0) * f).round() as u8, (ch(2) * f).round() as u8, (ch(4) * f).round() as u8)
}

/// Screen point of world (x, y, z) for a solid whose base center sits at (cx, cy).
fn p(cx: f64, cy: f64, x: f64, y: f64, z: f64) -> (f64, f64) {
    (cx + (x - y) * C, cy + (x + y) * 0.5 - z)
}

fn poly(pts: &[(f64, f64)], fill: &str) -> String {
    let pts: Vec<String> = pts.iter().map(|(x, y)| format!("{x:.1},{y:.1}")).collect();
    format!(r#"<polygon points="{}" fill="{fill}" stroke="{INK}" stroke-width="1.6" stroke-linejoin="round"/>"#, pts.join(" "))
}

/// A box w (x axis) by d (y axis), h tall, its base centered on (cx, cy).
pub fn block(cx: f64, cy: f64, w: f64, d: f64, h: f64, color: &str) -> String {
    let (a, b) = (w / 2.0, d / 2.0);
    let top = [p(cx, cy, -a, -b, h), p(cx, cy, a, -b, h), p(cx, cy, a, b, h), p(cx, cy, -a, b, h)];
    let left = [p(cx, cy, -a, b, 0.0), p(cx, cy, a, b, 0.0), p(cx, cy, a, b, h), p(cx, cy, -a, b, h)];
    let right = [p(cx, cy, a, -b, 0.0), p(cx, cy, a, b, 0.0), p(cx, cy, a, b, h), p(cx, cy, a, -b, h)];
    poly(&left, &shade(color, 0.7)) + &poly(&right, &shade(color, 0.48)) + &poly(&top, color)
}

/// A flat rectangle lying on the plane z of a solid centered on (cx, cy): world corners (x0, y0) to (x1, y1).
fn face(cx: f64, cy: f64, (x0, y0, x1, y1): (f64, f64, f64, f64), z: f64, fill: &str) -> String {
    let pts = [p(cx, cy, x0, y0, z), p(cx, cy, x1, y0, z), p(cx, cy, x1, y1, z), p(cx, cy, x0, y1, z)];
    let pts: Vec<String> = pts.iter().map(|(x, y)| format!("{x:.1},{y:.1}")).collect();
    format!(r#"<polygon points="{}" fill="{fill}"/>"#, pts.join(" "))
}

/// A document tile: two dark sheets under a colored one, with text lines on top.
pub fn tile(cx: f64, cy: f64, s: f64, color: &str) -> String {
    let mut o = block(cx, cy + 14.0, s, s, 7.0, "#2A2A31") + &block(cx, cy + 7.0, s, s, 7.0, "#34343C") + &block(cx, cy, s, s, 9.0, color);
    for (i, f) in [-0.24, -0.04, 0.16].iter().enumerate() {
        let y = f * s;
        let x1 = if i == 2 { 0.02 * s } else { 0.3 * s };
        o.push_str(&face(cx, cy, (-0.3 * s, y, x1, y + 0.08 * s), 9.0, INK));
    }
    o
}

fn grid(id: &str, w: f64, h: f64) -> String {
    format!(r##"<defs><pattern id="{id}" width="80" height="80" patternUnits="userSpaceOnUse"><path d="M80 0H0V80" fill="none" stroke="#1D1D22" stroke-width="1"/></pattern></defs><rect width="{w}" height="{h}" fill="url(#{id})"/>"##)
}

fn text(x: f64, y: f64, size: f64, fill: &str, anchor: &str, t: &str) -> String {
    format!(r#"<text x="{x:.1}" y="{y:.1}" font-size="{size}" fill="{fill}" text-anchor="{anchor}" font-family="JetBrains Mono,ui-monospace,monospace" letter-spacing="{ls}">{}</text>"#, esc(t), ls = if size < 16.0 { 0.3 } else { 1.5 })
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A line with a colored dash running along it, toward its end.
fn wire(d: &str, color: &str, delay: f64) -> String {
    format!(r#"<path d="{d}" fill="none" stroke="{LINE}" stroke-width="2"/><path class="flow" d="{d}" fill="none" stroke="{color}" stroke-width="4" stroke-linecap="round" style="animation-delay:{delay:.1}s"/>"#)
}

/// Home: your AI on top, BTB in the middle, six datasets around it, data flowing in.
pub fn hub() -> String {
    let (w, h) = (1000.0, 660.0);
    let mut o = format!(r#"<svg class="iso" viewBox="0 0 {w} {h}" role="img" aria-label="Your AI connects to BTB, which reads wallets, pools, yields, borrowing, real world assets and transactions">"#);
    o.push_str(&grid("hubgrid", w, h));
    let rows = [170.0, 370.0, 570.0];
    let left = [("Wallets", MAGENTA), ("Pools", BLUE), ("Yields", GREEN)];
    let right = [("Borrowing", CYAN), ("RWA", VIOLET), ("Transactions", ORANGE)];
    // Wires first, under the solids.
    o.push_str(&wire("M500 60 V230", RED, 0.0));
    for (i, y) in rows.iter().enumerate() {
        let (lx, rx) = if i == 1 { (370.0, 630.0) } else { (500.0, 500.0) };
        o.push_str(&wire(&format!("M265 {y} H{lx}"), left[i].1, i as f64 * 0.7));
        o.push_str(&wire(&format!("M735 {y} H{rx}"), right[i].1, 0.35 + i as f64 * 0.7));
    }
    o.push_str(&wire("M500 570 V470", WHITE, 1.2));
    o.push_str(&text(500.0, 44.0, 20.0, "#C9C9D1", "middle", "YOUR AI"));
    for (i, y) in rows.iter().enumerate() {
        o.push_str(&tile(200.0, *y - 10.0, 84.0, left[i].1));
        o.push_str(&text(200.0, y + 72.0, 22.0, "#D4D4DB", "middle", left[i].0));
        o.push_str(&tile(800.0, *y - 10.0, 84.0, right[i].1));
        o.push_str(&text(800.0, y + 72.0, 22.0, "#D4D4DB", "middle", right[i].0));
    }
    o.push_str(&block(500.0, 385.0, 160.0, 160.0, 14.0, "#1E1E24"));
    o.push_str(&block(500.0, 372.0, 104.0, 104.0, 104.0, WHITE));
    o.push_str(r##"<text x="500" y="277" font-size="30" font-weight="800" fill="#0B0B0D" text-anchor="middle" font-family="Inter,system-ui,sans-serif" letter-spacing="1">BTB</text>"##);
    o.push_str("</svg>");
    o
}

/// The BTB mark: a white cube on a dark plinth.
pub fn mark() -> String {
    let mut o = String::from(r#"<svg class="iso" viewBox="0 0 240 230" role="img" aria-label="BTB">"#);
    o.push_str(&block(120.0, 168.0, 150.0, 150.0, 12.0, "#1E1E24"));
    o.push_str(&block(120.0, 156.0, 96.0, 96.0, 96.0, WHITE));
    o.push_str(r##"<text x="120" y="70" font-size="26" font-weight="800" fill="#0B0B0D" text-anchor="middle" font-family="Inter,system-ui,sans-serif">BTB</text>"##);
    o.push_str("</svg>");
    o
}

/// Sign links: the layers a transaction passes before it reaches your wallet, the signature on top.
pub fn layers() -> String {
    let (w, h) = (720.0, 560.0);
    let mut o = format!(r#"<svg class="iso" viewBox="0 0 {w} {h}" role="img" aria-label="Every transaction is dry run, decoded and summarized before you sign">"#);
    o.push_str(&grid("laygrid", w, h));
    let (cx, pw, pd) = (320.0, 300.0, 220.0);
    let labels = ["Dry run", "Decoded", "Pay and get", "You sign"];
    let ys = [470.0, 400.0, 330.0, 250.0];
    for (i, cy) in ys.iter().enumerate() {
        let top = i == 3;
        o.push_str(&block(cx, *cy, pw, pd, 12.0, if top { WHITE } else { "#1C1C22" }));
        if !top {
            o.push_str(&face(cx, *cy, (-130.0, -90.0, -20.0, -60.0), 12.0, "#26262D"));
            o.push_str(&face(cx, *cy, (20.0, 30.0, 130.0, 80.0), 12.0, "#26262D"));
        }
        let (lx, ly) = p(cx, *cy, pw / 2.0, -pd / 2.0, 12.0);
        o.push_str(&text(lx + 26.0, ly + 8.0, 19.0, if top { "#FFFFFF" } else { "#8A8A94" }, "start", labels[i]));
    }
    // The top sheet: a header bar, three colored blocks, text lines.
    let cy = ys[3];
    o.push_str(&face(cx, cy, (-130.0, -95.0, 130.0, -72.0), 12.0, INK));
    o.push_str(&face(cx, cy, (-130.0, -55.0, -40.0, 20.0), 12.0, MAGENTA));
    o.push_str(&face(cx, cy, (-30.0, -55.0, 60.0, 20.0), 12.0, CYAN));
    o.push_str(&face(cx, cy, (70.0, -55.0, 130.0, 20.0), 12.0, ORANGE));
    for (i, y) in [38.0, 55.0, 72.0].iter().enumerate() {
        o.push_str(&face(cx, cy, (-130.0, *y, if i == 2 { 10.0 } else { 90.0 }, y + 8.0), 12.0, "#9A9AA3"));
    }
    o.push_str("</svg>");
    o
}

/// Live towers: one per item, height by value (square root, so small ones still show), grown in on load.
/// items: (label under, value, text over). Empty items give an empty string.
pub fn towers(id: &str, items: &[(String, f64, String)]) -> String {
    let items: Vec<&(String, f64, String)> = items.iter().filter(|i| i.1.is_finite() && i.1 >= 0.0).collect();
    if items.is_empty() {
        return String::new();
    }
    let (w, h) = (1000.0, 400.0);
    let base = 300.0;
    let max = items.iter().map(|i| i.1).fold(0.0, f64::max).max(1e-9);
    let step = (w - 60.0) / items.len() as f64;
    let s = (step * 0.5).min(56.0);
    let mut o = format!(r#"<svg class="iso" viewBox="0 0 {w} {h}" role="img" aria-label="Chart">"#);
    o.push_str(&grid(id, w, h));
    o.push_str(&format!(r#"<path d="M20 {b} H980" stroke="{LINE}" stroke-width="2"/>"#, b = base + s * 0.5 + 6.0));
    for (i, (label, v, top)) in items.iter().enumerate() {
        let cx = 30.0 + step * (i as f64 + 0.5);
        let hh = 14.0 + 200.0 * (v / max).sqrt();
        let color = PALETTE[i % PALETTE.len()];
        o.push_str(&format!(r#"<g class="grow" style="animation-delay:{}ms">{}</g>"#, i * 70, block(cx, base, s, s, hh, color)));
        o.push_str(&text(cx, base - hh - s * 0.5 - 12.0, 15.0, "#E4E4EA", "middle", top));
        // Names on two lines ("Uniswap" over "V3"), cut to fit the column.
        let fit = ((step / 7.8) as usize).max(4);
        let (a, b) = label.split_once(' ').unwrap_or((label.as_str(), ""));
        for (k, part) in [a, b].iter().enumerate().filter(|(_, x)| !x.is_empty()) {
            let cut: String = part.chars().take(fit).collect();
            o.push_str(&text(cx, base + s * 0.5 + 32.0 + k as f64 * 18.0, 13.0, "#8A8A94", "middle", &cut));
        }
    }
    o.push_str("</svg>");
    o
}

#[cfg(test)]
mod tests {
    #[test]
    fn draws() {
        assert!(super::hub().contains("<polygon"));
        assert!(super::layers().ends_with("</svg>"));
        assert!(super::towers("t", &[("A".into(), 1.0, "1%".into()), ("B".into(), 4.0, "4%".into())]).contains("grow"));
        assert_eq!(super::towers("t", &[]), "");
        assert_eq!(super::shade("#FFFFFF", 0.5), "#808080");
    }
}
