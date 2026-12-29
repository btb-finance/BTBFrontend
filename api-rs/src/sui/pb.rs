//! The little of protocol buffers that Sui's gRPC interface needs: write a request, read an answer. Field numbers come
//! from Sui's published files (github.com/MystenLabs/sui-apis, proto/sui/rpc/v2).

use serde_json::{json, Map, Value};

/// A message being written.
#[derive(Default, Clone)]
pub struct W(pub Vec<u8>);

fn varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

impl W {
    pub fn u64(mut self, field: u32, v: u64) -> Self {
        varint(&mut self.0, (field as u64) << 3);
        varint(&mut self.0, v);
        self
    }
    pub fn bytes(mut self, field: u32, b: &[u8]) -> Self {
        varint(&mut self.0, (field as u64) << 3 | 2);
        varint(&mut self.0, b.len() as u64);
        self.0.extend_from_slice(b);
        self
    }
    pub fn str(self, field: u32, s: &str) -> Self {
        self.bytes(field, s.as_bytes())
    }
    pub fn msg(self, field: u32, m: W) -> Self {
        self.bytes(field, &m.0)
    }
    /// A google.protobuf.FieldMask: which fields the node should send.
    pub fn mask(self, field: u32, paths: &[&str]) -> Self {
        let m = paths.iter().fold(W::default(), |m, p| m.str(1, p));
        self.msg(field, m)
    }
}

/// A field as read.
#[derive(Clone, Copy, Debug)]
enum F<'a> {
    Num(u64),
    Bytes(&'a [u8]),
}

/// A message as read: its fields in order. Fields it does not know are kept and ignored.
#[derive(Clone, Debug, Default)]
pub struct M<'a>(Vec<(u32, F<'a>)>);

fn take_varint(d: &[u8], at: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for i in 0..10 {
        let b = *d.get(*at)?;
        *at += 1;
        v |= ((b & 0x7f) as u64).checked_shl(7 * i)?;
        if b & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

impl<'a> M<'a> {
    /// None when the bytes are not a whole message.
    pub fn read(d: &'a [u8]) -> Option<M<'a>> {
        let mut out = Vec::new();
        let mut at = 0;
        while at < d.len() {
            let tag = take_varint(d, &mut at)?;
            let field = u32::try_from(tag >> 3).ok().filter(|f| *f > 0)?;
            let mut take = |n: usize| {
                let b = d.get(at..at.checked_add(n)?)?;
                at += n;
                Some(b)
            };
            let v = match tag & 7 {
                0 => F::Num(take_varint(d, &mut at)?),
                1 => F::Num(u64::from_le_bytes(take(8)?.try_into().ok()?)),
                5 => F::Num(u32::from_le_bytes(take(4)?.try_into().ok()?) as u64),
                2 => {
                    let n = usize::try_from(take_varint(d, &mut at)?).ok()?;
                    let b = d.get(at..at.checked_add(n)?)?;
                    at += n;
                    F::Bytes(b)
                }
                _ => return None,
            };
            out.push((field, v));
        }
        Some(M(out))
    }
    pub fn bytes(&self, field: u32) -> Option<&'a [u8]> {
        self.0.iter().rev().find_map(|(f, v)| match v { F::Bytes(b) if *f == field => Some(*b), _ => None })
    }
    pub fn str(&self, field: u32) -> Option<&'a str> {
        self.bytes(field).and_then(|b| std::str::from_utf8(b).ok())
    }
    pub fn u64(&self, field: u32) -> Option<u64> {
        self.0.iter().rev().find_map(|(f, v)| match v { F::Num(n) if *f == field => Some(*n), _ => None })
    }
    pub fn msg(&self, field: u32) -> Option<M<'a>> {
        M::read(self.bytes(field)?)
    }
    pub fn msgs(&self, field: u32) -> Vec<M<'a>> {
        self.0.iter().filter_map(|(f, v)| match v { F::Bytes(b) if *f == field => M::read(b), _ => None }).collect()
    }
}

/// A google.protobuf.Value as JSON (how a node shows a Move object).
pub fn value(m: &M, deep: usize) -> Value {
    if deep > 60 {
        return Value::Null;
    }
    match m.0.last() {
        // Protobuf has one kind of number; a whole one stays whole (u8 and u32 fields come this way).
        Some((2, F::Num(n))) => match f64::from_bits(*n) {
            x if x.fract() == 0.0 && (0.0..9e15).contains(&x) => json!(x as u64),
            x => json!(x),
        },
        Some((3, F::Bytes(b))) => json!(String::from_utf8_lossy(b)),
        Some((4, F::Num(n))) => json!(*n != 0),
        Some((5, F::Bytes(b))) => {
            let mut out = Map::new();
            for e in M::read(b).unwrap_or_default().msgs(1) {
                if let Some(k) = e.str(1) {
                    out.insert(k.into(), e.msg(2).map_or(Value::Null, |v| value(&v, deep + 1)));
                }
            }
            Value::Object(out)
        }
        Some((6, F::Bytes(b))) => Value::Array(M::read(b).unwrap_or_default().msgs(1).iter().map(|v| value(v, deep + 1)).collect()),
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_reads_back() {
        let w = W::default().str(1, "0x2").u64(2, 300).msg(3, W::default().bytes(2, &[1, 2])).msg(3, W::default()).mask(4, &["json", "owner"]);
        assert_eq!(&w.0[..8], &[0x0a, 3, b'0', b'x', b'2', 0x10, 0xac, 0x02]);
        let m = M::read(&w.0).unwrap();
        assert_eq!((m.str(1), m.u64(2), m.msgs(3).len()), (Some("0x2"), Some(300), 2));
        assert_eq!(m.msgs(3)[0].bytes(2), Some(&[1u8, 2][..]));
        assert_eq!(m.msg(4).unwrap().0.len(), 2);
        assert_eq!((m.str(2), m.u64(1), m.u64(9)), (None, None, None));
    }

    #[test]
    fn cut_or_wrong_bytes_are_refused() {
        let w = W::default().str(1, "hello").u64(2, u64::MAX).0;
        assert_eq!(M::read(&w).unwrap().u64(2), Some(u64::MAX));
        for n in 1..w.len() {
            // Cut between two fields is a whole, shorter message; cut inside one is not.
            assert_eq!(M::read(&w[..n]).is_some(), n == 7, "{n}");
        }
        assert!(M::read(&[0x0a, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01]).is_none());
        assert!(M::read(&[0x03]).is_none() && M::read(&[0x00, 1]).is_none());
    }

    #[test]
    fn values_become_json() {
        // Field 2, eight bytes.
        let num = |x: f64| value(&M::read(&[&[0x11u8][..], &x.to_le_bytes()].concat()).unwrap(), 0);
        let s = |t: &str| W::default().str(3, t);
        let list = W::default().msg(6, W::default().msg(1, s("a")).msg(1, W::default().u64(4, 1)).msg(1, W::default().u64(1, 0)));
        let v = W::default().msg(5, W::default().msg(1, W::default().str(1, "k").msg(2, list)));
        assert_eq!(value(&M::read(&v.0).unwrap(), 0), json!({ "k": ["a", true, null] }));
        assert_eq!((num(9.0), num(0.5), num(-3.0)), (json!(9), json!(0.5), json!(-3.0)));
    }
}
