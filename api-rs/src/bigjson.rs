//! Large JSON lists read one row at a time. DefiLlama's pool list is 12.6 MB of text and about 80 MB as a JSON tree (twice that once copied);
//! unpacking all of it to keep a few hundred rows left the process that much bigger afterwards.

use serde::de::{DeserializeSeed, Deserializer, Error, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::fmt;

/// Calls `row` with every row of the list in `body`: the list itself, or the one under `field` of an object.
pub fn each(body: &[u8], field: Option<&str>, mut row: impl FnMut(Value)) -> Result<(), serde_json::Error> {
    let mut d = serde_json::Deserializer::from_slice(body);
    match field {
        Some(field) => d.deserialize_map(Under { field, row: &mut row }),
        None => Rows(&mut row).deserialize(&mut d),
    }?;
    d.end()
}

/// Downloads a large list and keeps what `keep` returns for each row.
pub async fn fetch<T>(req: reqwest::RequestBuilder, field: Option<&str>, mut keep: impl FnMut(Value) -> Option<T>) -> anyhow::Result<Vec<T>> {
    let body = req.send().await?.error_for_status()?.bytes().await?;
    let mut out = Vec::new();
    each(&body, field, |v| out.extend(keep(v)))?;
    Ok(out)
}

/// Gives back the room a tree got while it grew: an object read field by field ends with space for up to twice its fields.
/// Same content, same order.
pub fn trim(v: &mut Value) {
    match v {
        Value::String(s) => s.shrink_to_fit(),
        Value::Array(a) => {
            a.iter_mut().for_each(trim);
            a.shrink_to_fit();
        }
        Value::Object(m) => {
            let old = std::mem::take(m);
            *m = serde_json::Map::with_capacity(old.len());
            for (mut k, mut x) in old {
                k.shrink_to_fit();
                trim(&mut x);
                m.insert(k, x);
            }
        }
        _ => {}
    }
}

struct Rows<'a, F>(&'a mut F);

impl<'de, F: FnMut(Value)> DeserializeSeed<'de> for Rows<'_, F> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de, F: FnMut(Value)> Visitor<'de> for Rows<'_, F> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a list")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<(), A::Error> {
        while let Some(v) = a.next_element::<Value>()? {
            (self.0)(v);
        }
        Ok(())
    }
}

struct Under<'a, F> {
    field: &'a str,
    row: &'a mut F,
}

impl<'de, F: FnMut(Value)> Visitor<'de> for Under<'_, F> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "an object with a list under \"{}\"", self.field)
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<(), A::Error> {
        let mut found = false;
        while let Some(k) = a.next_key::<String>()? {
            if k == self.field {
                a.next_value_seed(Rows(&mut *self.row))?;
                found = true;
            } else {
                a.next_value::<IgnoredAny>()?;
            }
        }
        if found { Ok(()) } else { Err(A::Error::custom(format!("no \"{}\" in the answer", self.field))) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn all(body: &str, field: Option<&str>) -> Result<Vec<Value>, serde_json::Error> {
        let mut v = vec![];
        each(body.as_bytes(), field, |x| v.push(x)).map(|_| v)
    }

    #[test]
    fn trimmed_trees_say_the_same() {
        let text = r#"{"z":1,"a":[1.5,null,{"k":"v","b":true,"c":[],"d":{}}],"m":"text","n":-0.0,"e":1e300,"o":18446744073709551615}"#;
        let mut v: Value = serde_json::from_str(text).unwrap();
        let before = v.clone();
        trim(&mut v);
        assert_eq!((v.to_string(), &v), (before.to_string(), &before));
    }

    #[test]
    fn reads_rows() {
        assert_eq!(all(r#"{"status":"ok","data":[{"a":1},{"a":[2]}],"x":{"data":[9]}}"#, Some("data")).unwrap(), vec![json!({ "a": 1 }), json!({ "a": [2] })]);
        assert_eq!(all("[1,2]", None).unwrap(), vec![json!(1), json!(2)]);
        assert!(all(r#"{"error":"busy"}"#, Some("data")).is_err());
        assert!(all(r#"{"data":[{"a":1},"#, Some("data")).is_err(), "a cut off answer");
    }

    /// LLAMA_JSON=pools.json cargo test --release big_list -- --ignored --nocapture
    #[test]
    #[ignore]
    fn big_list() {
        let body = std::fs::read(std::env::var("LLAMA_JSON").unwrap()).unwrap();
        let keep = |p: &Value| p["exposure"].as_str() == Some("single") && p["tvlUsd"].as_f64().unwrap_or(0.0) >= 1e5;
        let base = crate::memreport::live_mb();
        let (mut rows, mut top) = (vec![], base);
        let t = std::time::Instant::now();
        each(&body, Some("data"), |v| {
            if keep(&v) {
                rows.push(v);
            }
            top = top.max(crate::memreport::live_mb());
        })
        .unwrap();
        println!("row by row: +{} MB at most, {:?}", top - base, t.elapsed());
        let (now, t) = (crate::memreport::live_mb(), std::time::Instant::now());
        let tree: Value = serde_json::from_slice(&body).unwrap();
        println!("whole tree: +{} MB, {:?}", crate::memreport::live_mb() - now, t.elapsed());
        let old: Vec<Value> = tree["data"].as_array().unwrap().iter().filter(|p| keep(p)).cloned().collect();
        assert_eq!(rows, old);
        println!("same {} rows", rows.len());
    }
}
