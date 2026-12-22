//! PSX's daily market summary: /download/mkt_summary/<YYYY-MM-DD>.Z, a zip holding one pipe-separated file:
//!   15OCT2026|LUCK|0804|Lucky Cement|402.85|407|398.25|403.96|555076|400.9|||
//!   date      symbol sector name     open   high low    close  volume ldcp
//! The only public source of every symbol's full session now that PSX's EOD and market-watch feeds are closed.

use std::io::Read;

#[derive(Debug, Clone, serde::Serialize)]
pub struct SummaryBar {
    pub symbol: String,
    pub trade_date: String,
    pub open: Option<f64>,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub close: f64,
    pub volume: Option<f64>,
    pub ldcp: Option<f64>,
    /// The company name and PSX sector code the file carries on every line.
    pub name: String,
    pub sector_code: String,
}

fn iso_date(raw: &str) -> Option<String> {
    let u = raw.trim().to_uppercase();
    if u.len() != 9 || !u.is_ascii() {
        return None;
    }
    let m = ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"].iter().position(|x| *x == &u[2..5])? + 1;
    let (dd, yy) = (&u[0..2], &u[5..9]);
    (dd.chars().all(|c| c.is_ascii_digit()) && yy.chars().all(|c| c.is_ascii_digit())).then(|| format!("{yy}-{m:02}-{dd}"))
}

fn num(s: Option<&str>) -> Option<f64> {
    let t = s?.trim();
    if t.is_empty() { None } else { t.parse::<f64>().ok().filter(|x| x.is_finite()) }
}

/// Bars that traded: lines with no volume (did not trade) and futures (LUCK-DEC) are left out.
pub fn parse(text: &str) -> Vec<SummaryBar> {
    let pos = |v: Option<f64>| v.filter(|x| *x > 0.0);
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split('|').collect();
            if f.len() < 10 {
                return None;
            }
            let trade_date = iso_date(f[0])?;
            let symbol = f[1].trim().to_uppercase();
            if symbol.is_empty() || symbol.contains('-') {
                return None;
            }
            let close = num(Some(f[7])).filter(|c| *c > 0.0)?;
            let volume = num(Some(f[8])).filter(|v| *v > 0.0)?;
            Some(SummaryBar { symbol, trade_date, open: pos(num(Some(f[4]))), high: pos(num(Some(f[5]))), low: pos(num(Some(f[6]))), close, volume: Some(volume), ldcp: pos(num(Some(f[9]))), name: f[3].trim().to_string(), sector_code: f[2].trim().to_string() })
        })
        .collect()
}

/// The first file of a zip archive, as text.
pub fn unzip_first(bytes: &[u8]) -> Result<String, String> {
    let u32le = |i: usize| bytes.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let u16le = |i: usize| bytes.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let lo = bytes.len().saturating_sub(65_557);
    let eocd = (lo..bytes.len().saturating_sub(21)).rev().find(|i| u32le(*i) == Some(0x0605_4b50)).ok_or("not a zip archive")?;
    let cd = u32le(eocd + 16).ok_or("bad zip")? as usize;
    if u32le(cd) != Some(0x0201_4b50) {
        return Err("bad zip central directory".into());
    }
    let method = u16le(cd + 10).ok_or("bad zip")?;
    let comp = u32le(cd + 20).ok_or("bad zip")? as usize;
    let local = u32le(cd + 42).ok_or("bad zip")? as usize;
    if u32le(local) != Some(0x0403_4b50) {
        return Err("bad zip local header".into());
    }
    let start = local + 30 + u16le(local + 26).ok_or("bad zip")? + u16le(local + 28).ok_or("bad zip")?;
    let data = bytes.get(start..start + comp).ok_or("zip data cut short")?;
    match method {
        0 => Ok(String::from_utf8_lossy(data).into_owned()),
        8 => {
            let mut s = String::new();
            flate2::read::DeflateDecoder::new(data).read_to_string(&mut s).map_err(|e| e.to_string())?;
            Ok(s)
        }
        m => Err(format!("unsupported zip compression {m}")),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn lines() {
        let b = super::parse("15OCT2026|LUCK|0804|Lucky Cement|402.85|407|398.25|403.96|555076|400.9|||\n15OCT2026|LUCK-DEC|0804|x|1|1|1|1|1|1|||\n15OCT2026|ZZZ|0804|x|1|1|1|1||1|||");
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].trade_date, "2026-10-15");
        assert_eq!(b[0].close, 403.96);
    }
}

#[cfg(test)]
mod live {
    #[test]
    fn real_file() {
        let Ok(b) = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/psx/mkt_2026-12-04.Z")) else { return };
        let bars = super::parse(&super::unzip_first(&b).expect("unzip"));
        println!("bars {} first {:?}", bars.len(), bars.iter().find(|x| x.symbol == "LUCK"));
        assert!(bars.len() > 300);
    }
}
