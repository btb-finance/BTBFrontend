//! Isometric SVG charts for the site, made in Rust: live towers built from blocks.
//! Each solid is three flat faces (top bright, left darker, right darkest) on a 30 degree grid: it reads as 3D,
//! weighs a few KB, and costs the browser nothing to draw.

pub const MAGENTA: &str = "#D946EF";
pub const CYAN: &str = "#22D3EE";
pub const BLUE: &str = "#3B82F6";
pub const VIOLET: &str = "#8B8CF8";
pub const GREEN: &str = "#34D399";
pub const ORANGE: &str = "#F59E0B";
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

fn grid(id: &str, w: f64, h: f64) -> String {
    format!(r##"<defs><pattern id="{id}" width="80" height="80" patternUnits="userSpaceOnUse"><path d="M80 0H0V80" fill="none" stroke="#1D1D22" stroke-width="1"/></pattern></defs><rect width="{w}" height="{h}" fill="url(#{id})"/>"##)
}

fn text(x: f64, y: f64, size: f64, fill: &str, anchor: &str, t: &str) -> String {
    format!(r#"<text x="{x:.1}" y="{y:.1}" font-size="{size}" fill="{fill}" text-anchor="{anchor}" font-family="JetBrains Mono,ui-monospace,monospace" letter-spacing="{ls}">{}</text>"#, esc(t), ls = if size < 16.0 { 0.3 } else { 1.5 })
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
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
        assert!(super::towers("t", &[("A".into(), 1.0, "1%".into()), ("B".into(), 4.0, "4%".into())]).contains("grow"));
        assert_eq!(super::towers("t", &[]), "");
        assert_eq!(super::shade("#FFFFFF", 0.5), "#808080");
    }
}
