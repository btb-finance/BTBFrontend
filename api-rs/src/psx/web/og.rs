//! The card WhatsApp, X and search show when a stock page is shared: ticker, price, the session's move, P/E and
//! yield, drawn straight into a 1200x630 PNG (ported from the Next app's opengraph-image.tsx).
//!
//! Text is rasterised with `ab_glyph` from the Geist font the original card used. Cards are kept for an hour
//! because prices change once a day.

use super::*;
use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};
use axum::extract::Path;

const W: usize = 1200;
const H: usize = 630;
const FONT: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/psx/fonts/Geist-Regular.ttf"));

type Rgb = [u8; 3];

struct Canvas {
    px: Vec<u8>,
    font: FontRef<'static>,
}

fn hex(s: u32) -> Rgb {
    [(s >> 16) as u8, (s >> 8) as u8, s as u8]
}

impl Canvas {
    fn new(bg: Rgb) -> Option<Canvas> {
        let mut px = Vec::with_capacity(W * H * 3);
        for _ in 0..W * H {
            px.extend_from_slice(&bg);
        }
        Some(Canvas { px, font: FontRef::try_from_slice(FONT).ok()? })
    }

    fn blend(&mut self, x: i32, y: i32, c: Rgb, a: f32) {
        if x < 0 || y < 0 || x >= W as i32 || y >= H as i32 || a <= 0.0 {
            return;
        }
        let i = (y as usize * W + x as usize) * 3;
        let a = a.min(1.0);
        for k in 0..3 {
            self.px[i + k] = (self.px[i + k] as f32 * (1.0 - a) + c[k] as f32 * a).round() as u8;
        }
    }

    /// A rounded rectangle with a one pixel soft edge.
    fn rrect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgb) {
        let r = r.min(w / 2.0).min(h / 2.0);
        for py in (y.floor() as i32 - 1)..=((y + h).ceil() as i32 + 1) {
            for pxl in (x.floor() as i32 - 1)..=((x + w).ceil() as i32 + 1) {
                let (cx, cy) = (pxl as f32 + 0.5, py as f32 + 0.5);
                let dx = (cx - (x + w / 2.0)).abs() - (w / 2.0 - r);
                let dy = (cy - (y + h / 2.0)).abs() - (h / 2.0 - r);
                let d = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - r;
                self.blend(pxl, py, c, (0.5 - d).clamp(0.0, 1.0));
            }
        }
    }

    fn triangle(&mut self, x: f32, y: f32, size: f32, up: bool, c: Rgb) {
        for py in 0..(size.ceil() as i32 + 1) {
            let f = py as f32 / size;
            let half = if up { f * size / 2.0 } else { (1.0 - f) * size / 2.0 };
            let (x0, x1) = (x + size / 2.0 - half, x + size / 2.0 + half);
            for pxl in (x0.floor() as i32)..=(x1.ceil() as i32) {
                let cov = ((pxl as f32 + 1.0).min(x1) - (pxl as f32).max(x0)).clamp(0.0, 1.0);
                self.blend(pxl, y as i32 + py, c, cov);
            }
        }
    }

    /// Width of `text` at `size` with extra `spacing` per letter.
    fn width(&self, text: &str, size: f32, spacing: f32) -> f32 {
        let sf = self.font.as_scaled(PxScale::from(size));
        let mut w = 0.0;
        let mut prev = None;
        for ch in text.chars() {
            let id = self.font.glyph_id(ch);
            if let Some(p) = prev {
                w += sf.kern(p, id);
            }
            w += sf.h_advance(id) + spacing;
            prev = Some(id);
        }
        w
    }

    /// Draws `text` with its top at `top`; `bold` thickens the strokes (the font has one weight). Returns its width.
    fn text(&mut self, text: &str, x: f32, top: f32, size: f32, c: Rgb, bold: bool, spacing: f32) -> f32 {
        let scale = PxScale::from(size);
        let (ascent, offsets): (f32, &[f32]) = {
            let sf = self.font.as_scaled(scale);
            (sf.ascent(), if bold { &[0.0, 0.02, 0.04] } else { &[0.0] })
        };
        let base = top + ascent;
        let mut caret = x;
        let mut prev = None;
        let mut cov: Vec<(i32, i32, f32)> = Vec::new();
        for ch in text.chars() {
            let (id, adv, kern) = {
                let sf = self.font.as_scaled(scale);
                let id = self.font.glyph_id(ch);
                (id, sf.h_advance(id), prev.map(|p| sf.kern(p, id)).unwrap_or(0.0))
            };
            caret += kern;
            for off in offsets {
                let g = id.with_scale_and_position(scale, point(caret + off * size, base));
                if let Some(o) = self.font.outline_glyph(g) {
                    let b = o.px_bounds();
                    o.draw(|gx, gy, v| cov.push((b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32, v)));
                }
            }
            caret += adv + spacing;
            prev = Some(id);
        }
        for (px, py, v) in cov {
            self.blend(px, py, c, v);
        }
        caret - x
    }

    /// `text` cut with an ellipsis so it never passes `max` pixels.
    fn fit(&self, text: &str, size: f32, max: f32) -> String {
        if self.width(text, size, 0.0) <= max {
            return text.to_string();
        }
        let mut s: String = text.to_string();
        while !s.is_empty() && self.width(&format!("{s}\u{2026}"), size, 0.0) > max {
            s.pop();
        }
        format!("{}\u{2026}", s.trim_end())
    }

    fn png(&self) -> Vec<u8> {
        let mut raw = Vec::with_capacity(H * (W * 3 + 1));
        for y in 0..H {
            raw.push(0);
            raw.extend_from_slice(&self.px[y * W * 3..(y + 1) * W * 3]);
        }
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut z, &raw).ok();
        let idat = z.finish().unwrap_or_default();
        let mut png = vec![137, 80, 78, 71, 13, 10, 26, 10];
        let mut chunk = |kind: &[u8], data: &[u8]| {
            png.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let mut crc = flate2::Crc::new();
            crc.update(kind);
            crc.update(data);
            png.extend_from_slice(kind);
            png.extend_from_slice(data);
            png.extend_from_slice(&crc.sum().to_be_bytes());
        };
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&(W as u32).to_be_bytes());
        ihdr.extend_from_slice(&(H as u32).to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        chunk(b"IHDR", &ihdr);
        chunk(b"IDAT", &idat);
        chunk(b"IEND", &[]);
        png
    }
}

/// What the card shows.
pub struct Card {
    pub symbol: String,
    pub name: String,
    pub price: Option<String>,
    pub change: Option<(bool, String)>,
    pub pe: String,
    pub yield_pct: String,
}

/// Draws the card; None only if the font cannot be read.
pub fn render(card: &Card) -> Option<Vec<u8>> {
    let mut cv = Canvas::new(hex(0xf5f7fb))?;
    let (ink, soft, accent) = (hex(0x0b1220), hex(0x56617a), hex(0x3346d3));
    let pad = 64.0;

    // Top row: the ticker pill and the company name.
    let pill_w = cv.width(&card.symbol, 34.0, 0.0) + 44.0;
    cv.rrect(pad, pad, pill_w, 58.0, 29.0, ink);
    cv.text(&card.symbol, pad + 22.0, pad + 9.0, 34.0, [255, 255, 255], true, 0.0);
    let name = cv.fit(&card.name, 32.0, 820.0);
    cv.text(&name, pad + pill_w + 20.0, pad + 12.0, 32.0, hex(0x2a3448), false, 0.0);

    // Middle: the price and the session's move.
    let mid = 250.0;
    let mut x = pad;
    if let Some(p) = &card.price {
        x += cv.text(&format!("Rs {p}"), x, mid, 120.0, ink, true, -2.0) + 30.0;
    }
    if let Some((up, c)) = &card.change {
        let col = if *up { hex(0x0e7a57) } else { hex(0xb83a0a) };
        cv.triangle(x, mid + 92.0, 34.0, *up, col);
        cv.text(c, x + 34.0 + 14.0, mid + 66.0, 48.0, col, true, 0.0);
    }

    // Bottom: P/E and yield boxes, the site name on the right.
    let top = 428.0;
    let mut bx = pad;
    for (label, value) in [("P/E", &card.pe), ("Dividend yield", &card.yield_pct)] {
        let w = (cv.width(label, 26.0, 0.0) + 56.0).max(cv.width(value, 46.0, 0.0) + 56.0).max(240.0);
        cv.rrect(bx, top, w, 138.0, 24.0, hex(0xeef1f7));
        cv.text(label, bx + 28.0, top + 20.0, 26.0, soft, false, 0.0);
        cv.text(value, bx + 28.0, top + 62.0, 46.0, ink, true, 0.0);
        bx += w + 20.0;
    }
    let site = "psxlens.com";
    let sw = cv.width(site, 40.0, 0.0) + 2.0;
    cv.text(site, W as f32 - pad - sw, top + 40.0, 40.0, accent, true, 0.0);
    let note = "Delayed price \u{b7} not advice";
    let nw = cv.width(note, 24.0, 0.0);
    cv.text(note, W as f32 - pad - nw, top + 96.0, 24.0, soft, false, 0.0);
    Some(cv.png())
}

static CACHE: std::sync::OnceLock<Mutex<HashMap<String, (Instant, Arc<Vec<u8>>)>>> = std::sync::OnceLock::new();

/// `/stocks/{symbol}/opengraph-image.png`.
pub async fn stock_card(Path(raw): Path<String>) -> Response {
    let symbol = raw.to_uppercase();
    if !symbol.chars().all(|c| c.is_ascii_alphanumeric()) || symbol.is_empty() || symbol.len() > 16 {
        return not_found().await;
    }
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some((at, png)) = cache.lock().ok().and_then(|c| c.get(&symbol).cloned())
        && at.elapsed() < Duration::from_secs(3600)
    {
        return image(png);
    }
    let s = fetch(&format!("/v1/stocks/{symbol}"), 60).await;
    let empty = Value::Null;
    let v: &Value = s.as_ref().map(|s| body(s)).unwrap_or(&empty);
    let (qt, ans) = (v.at("quote"), v.at("derived").at("answers"));
    let chg = qt.at("change_pct").f();
    let card = Card {
        symbol: symbol.clone(),
        name: if v.at("company").at("name").st().is_empty() { "Pakistan Stock Exchange".into() } else { v.at("company").at("name").st().to_string() },
        price: qt.at("price").f().or(qt.at("ldcp").f()).map(|p| price(Some(p))),
        change: chg.map(|c| (c >= 0.0, pct(Some(c)))),
        pe: ans.at("expensive").at("pe").f().map(|p| format!("{p:.1}\u{d7}")).unwrap_or_default(),
        yield_pct: ans.at("pays").at("yield_pct").f().map(|y| format!("{y:.2}%")).unwrap_or_default(),
    };
    let Ok(Some(png)) = tokio::task::spawn_blocking(move || render(&card)).await else {
        return super::bytes("image/png", "public, max-age=3600", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/psx/web/src/app/opengraph-image.png")));
    };
    let png = Arc::new(png);
    // Only real stocks are kept (a made-up symbol would otherwise fill the cache), and never more than 400 cards.
    if v.at("company").at("name").is_present()
        && let Ok(mut c) = cache.lock()
    {
        if c.len() >= 400 {
            c.clear();
        }
        c.insert(symbol, (Instant::now(), png.clone()));
    }
    image(png)
}

fn image(png: Arc<Vec<u8>>) -> Response {
    let mut h = HeaderMap::new();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600, s-maxage=3600, stale-while-revalidate=86400"));
    (StatusCode::OK, h, png.as_ref().clone()).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_is_a_valid_png_with_ink() {
        let png = render(&Card { symbol: "OGDC".into(), name: "Oil & Gas Development Company Limited".into(), price: Some("418.50".into()), change: Some((true, "+1.23%".into())), pe: "6.4\u{d7}".into(), yield_pct: "9.80%".into() }).unwrap();
        assert_eq!(&png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        let mut dec = flate2::read::ZlibDecoder::new(&png[png.windows(4).position(|w| w == b"IDAT").unwrap() + 4..]);
        let mut raw = Vec::new();
        std::io::Read::read_to_end(&mut dec, &mut raw).ok();
        assert_eq!(raw.len(), H * (W * 3 + 1));
        // Dark ticker pill, price ink and the brand blue are all present.
        let has = |c: Rgb| raw.chunks(3).any(|p| p == c);
        assert!(has(hex(0x0b1220)) && has(hex(0x3346d3)) && has(hex(0x0e7a57)));
        std::fs::write(std::env::temp_dir().join("psx-og-test.png"), &png).unwrap();
    }

    #[test]
    fn long_names_are_cut() {
        let cv = Canvas::new([0, 0, 0]).unwrap();
        let t = cv.fit(&"Very Long Company Name Limited ".repeat(8), 32.0, 820.0);
        assert!(t.ends_with('\u{2026}') && cv.width(&t, 32.0, 0.0) <= 820.0);
    }
}
