//! Sui transactions as bytes (BCS), written by hand: a list of inputs and commands, and the envelope a wallet signs.
//! Enum numbers follow the published Rust types (MystenLabs/sui, crates/sui-types/src/transaction.rs).

/// Writes BCS: little endian numbers, lengths as ULEB128.
#[derive(Default, Clone)]
pub struct Bcs(pub Vec<u8>);

impl Bcs {
    pub fn uleb(&mut self, mut n: usize) -> &mut Self {
        while n >= 0x80 {
            self.0.push(n as u8 | 0x80);
            n >>= 7;
        }
        self.0.push(n as u8);
        self
    }
    pub fn raw(&mut self, b: &[u8]) -> &mut Self {
        self.0.extend_from_slice(b);
        self
    }
    pub fn vec(&mut self, b: &[u8]) -> &mut Self {
        self.uleb(b.len()).raw(b)
    }
    pub fn str(&mut self, s: &str) -> &mut Self {
        self.vec(s.as_bytes())
    }
    pub fn u16(&mut self, n: u16) -> &mut Self {
        self.raw(&n.to_le_bytes())
    }
    pub fn u64(&mut self, n: u64) -> &mut Self {
        self.raw(&n.to_le_bytes())
    }
}

/// Sui mainnet's own id: the digest of its first checkpoint.
const MAINNET: &str = "4btiuiMPvEENsttpZC7CZ53DruC3MAgfznDbASZ7DR6S";

/// 32 bytes of a 0x address of any length up to 64 digits.
pub fn addr(s: &str) -> Option<[u8; 32]> {
    let h = s.strip_prefix("0x")?;
    if h.is_empty() || h.len() > 64 || !h.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let full = format!("{h:0>64}");
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&full[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

pub fn hex(b: &[u8]) -> String {
    b.iter().fold(String::from("0x"), |s, x| s + &format!("{x:02x}"))
}

/// A Move type, as in a coin's address or a call's type arguments.
#[derive(Clone, Debug, PartialEq)]
pub enum Type {
    Plain(&'static str, u8),
    Vector(Box<Type>),
    Struct { package: [u8; 32], module: String, name: String, of: Vec<Type> },
}

const PLAIN: [(&str, u8); 9] = [("bool", 0), ("u8", 1), ("u64", 2), ("u128", 3), ("address", 4), ("signer", 5), ("u16", 8), ("u32", 9), ("u256", 10)];

fn ident(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && !s.as_bytes()[0].is_ascii_digit() && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// Splits at commas that are not inside < >.
fn parts(s: &str) -> Option<Vec<&str>> {
    let (mut deep, mut from, mut out) = (0i32, 0, Vec::new());
    for (i, c) in s.char_indices() {
        match c {
            '<' => deep += 1,
            '>' => deep -= 1,
            ',' if deep == 0 => {
                out.push(&s[from..i]);
                from = i + 1;
            }
            _ => {}
        }
        if deep < 0 {
            return None;
        }
    }
    out.push(&s[from..]);
    (deep == 0).then_some(out)
}

impl Type {
    pub fn parse(s: &str) -> Option<Type> {
        Type::parse_at(s, 0)
    }
    fn parse_at(s: &str, deep: usize) -> Option<Type> {
        let s = s.trim();
        if deep > 8 || s.len() > 2_000 {
            return None;
        }
        if let Some((n, v)) = PLAIN.iter().find(|(n, _)| *n == s) {
            return Some(Type::Plain(n, *v));
        }
        if let Some(inner) = s.strip_prefix("vector<").and_then(|x| x.strip_suffix('>')) {
            return Some(Type::Vector(Box::new(Type::parse_at(inner, deep + 1)?)));
        }
        let (head, of) = match s.split_once('<') {
            Some((h, rest)) => (h, parts(rest.strip_suffix('>')?)?.into_iter().map(|p| Type::parse_at(p, deep + 1)).collect::<Option<Vec<_>>>()?),
            None => (s, vec![]),
        };
        let mut it = head.split("::");
        let (package, module, name) = (addr(it.next()?)?, it.next()?, it.next()?);
        (it.next().is_none() && ident(module) && ident(name)).then(|| Type::Struct { package, module: module.into(), name: name.into(), of })
    }
    fn write(&self, b: &mut Bcs) {
        match self {
            Type::Plain(_, v) => b.0.push(*v),
            Type::Vector(t) => {
                b.0.push(6);
                t.write(b);
            }
            Type::Struct { package, module, name, of } => {
                b.0.push(7);
                b.raw(package).str(module).str(name).uleb(of.len());
                of.iter().for_each(|t| t.write(b));
            }
        }
    }
}

/// One way to write a type: small letters and 64 digits, but 0x2 for Sui's own packages. Names keep their letters.
impl std::fmt::Display for Type {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Type::Plain(n, _) => f.write_str(n),
            Type::Vector(t) => write!(f, "vector<{t}>"),
            Type::Struct { package, module, name, of } => {
                if package[..31].iter().all(|b| *b == 0) { write!(f, "0x{:x}", package[31])? } else { f.write_str(&hex(package))? }
                write!(f, "::{module}::{name}")?;
                if of.is_empty() { return Ok(()); }
                write!(f, "<{}>", of.iter().map(|t| t.to_string()).collect::<Vec<_>>().join(", "))
            }
        }
    }
}

/// The id of a dynamic field: Sui hashes its parent, its key and the key's type (docs.sui.io, dynamic fields).
pub fn field_id(parent: &[u8; 32], key: &[u8], of: &Type) -> [u8; 32] {
    let mut b = Bcs(vec![0xf0]);
    b.raw(parent).raw(&(key.len() as u64).to_le_bytes()).raw(key);
    of.write(&mut b);
    blake2b(&b.0)
}

/// BLAKE2b with 32 bytes out and no key (RFC 7693), as Sui makes its ids.
pub fn blake2b(data: &[u8]) -> [u8; 32] {
    const IV: [u64; 8] = [0x6a09e667f3bcc908, 0xbb67ae8584caa73b, 0x3c6ef372fe94f82b, 0xa54ff53a5f1d36f1, 0x510e527fade682d1, 0x9b05688c2b3e6c1f, 0x1f83d9abfb41bd6b, 0x5be0cd19137e2179];
    const S: [[usize; 16]; 10] = [
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15], [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3], [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
        [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8], [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13], [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
        [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11], [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10], [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
        [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
    ];
    const MIX: [[usize; 4]; 8] = [[0, 4, 8, 12], [1, 5, 9, 13], [2, 6, 10, 14], [3, 7, 11, 15], [0, 5, 10, 15], [1, 6, 11, 12], [2, 7, 8, 13], [3, 4, 9, 14]];
    let mut h = IV;
    h[0] ^= 0x0101_0020;
    let blocks: Vec<&[u8]> = if data.is_empty() { vec![&[]] } else { data.chunks(128).collect() };
    let mut done = 0u128;
    for (i, c) in blocks.iter().enumerate() {
        let mut full = [0u8; 128];
        full[..c.len()].copy_from_slice(c);
        let m: Vec<u64> = full.chunks(8).map(|w| w.iter().rev().fold(0, |n, b| n << 8 | *b as u64)).collect();
        done += c.len() as u128;
        let mut v = [0u64; 16];
        v[..8].copy_from_slice(&h);
        v[8..].copy_from_slice(&IV);
        v[12] ^= done as u64;
        v[13] ^= (done >> 64) as u64;
        if i + 1 == blocks.len() { v[14] = !v[14]; }
        for round in 0..12 {
            for (k, [a, b, c, d]) in MIX.into_iter().enumerate() {
                for (word, r1, r2) in [(S[round % 10][2 * k], 32, 24), (S[round % 10][2 * k + 1], 16, 63)] {
                    v[a] = v[a].wrapping_add(v[b]).wrapping_add(m[word]);
                    v[d] = (v[d] ^ v[a]).rotate_right(r1);
                    v[c] = v[c].wrapping_add(v[d]);
                    v[b] = (v[b] ^ v[c]).rotate_right(r2);
                }
            }
        }
        for k in 0..8 { h[k] ^= v[k] ^ v[k + 8]; }
    }
    let mut out = [0; 32];
    out.chunks_mut(8).zip(h).for_each(|(o, w)| o.copy_from_slice(&w.to_le_bytes()));
    out
}

/// An owned object at the version it has now.
#[derive(Clone, Debug, PartialEq)]
pub struct Ref {
    pub id: [u8; 32],
    pub version: u64,
    pub digest: [u8; 32],
}

impl Ref {
    fn write(&self, b: &mut Bcs) {
        b.raw(&self.id).u64(self.version).vec(&self.digest);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Pure(Vec<u8>),
    Owned(Ref),
    Shared { id: [u8; 32], since: u64, change: bool },
    /// Coins kept as the wallet's address balance rather than as objects: at most this much of one coin type.
    Funds { most: u64, coin: Type },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Arg {
    Gas,
    In(u16),
    Out(u16),
    /// One of several results of a command.
    Nth(u16, u16),
}

impl Arg {
    fn write(self, b: &mut Bcs) {
        match self {
            Arg::Gas => b.0.push(0),
            Arg::In(i) => { b.0.push(1); b.u16(i); }
            Arg::Out(i) => { b.0.push(2); b.u16(i); }
            Arg::Nth(i, j) => { b.0.push(3); b.u16(i).u16(j); }
        }
    }
    /// The n-th value a command gave back.
    pub fn nth(self, n: u16) -> Arg {
        match self { Arg::Out(i) => Arg::Nth(i, n), x => x }
    }
}

#[derive(Clone, Debug)]
enum Cmd {
    Call { package: [u8; 32], module: String, function: String, types: Vec<Type>, args: Vec<Arg> },
    Transfer(Vec<Arg>, Arg),
    Split(Arg, Vec<Arg>),
    Merge(Arg, Vec<Arg>),
}

fn args(b: &mut Bcs, a: &[Arg]) {
    b.uleb(a.len());
    a.iter().for_each(|x| x.write(b));
}

/// A programmable transaction being put together.
#[derive(Clone, Debug, Default)]
pub struct Ptb {
    pub inputs: Vec<Input>,
    cmds: Vec<Cmd>,
}

impl Ptb {
    fn input(&mut self, i: Input) -> Arg {
        Arg::In(match self.inputs.iter().position(|x| *x == i) {
            Some(n) => n,
            None => { self.inputs.push(i); self.inputs.len() - 1 }
        } as u16)
    }
    pub fn pure(&mut self, b: Vec<u8>) -> Arg {
        self.input(Input::Pure(b))
    }
    pub fn u64(&mut self, n: u64) -> Arg {
        self.pure(n.to_le_bytes().to_vec())
    }
    pub fn u128(&mut self, n: u128) -> Arg {
        self.pure(n.to_le_bytes().to_vec())
    }
    pub fn u32(&mut self, n: u32) -> Arg {
        self.pure(n.to_le_bytes().to_vec())
    }
    pub fn u8(&mut self, n: u8) -> Arg {
        self.pure(vec![n])
    }
    pub fn bool(&mut self, v: bool) -> Arg {
        self.pure(vec![v as u8])
    }
    pub fn address(&mut self, a: &[u8; 32]) -> Arg {
        self.pure(a.to_vec())
    }
    pub fn owned(&mut self, r: Ref) -> Arg {
        self.input(Input::Owned(r))
    }
    pub fn funds(&mut self, most: u64, coin: Type) -> Arg {
        self.input(Input::Funds { most, coin })
    }
    /// A shared object. One object is one input: a read and a change of it become one that changes.
    pub fn shared(&mut self, id: [u8; 32], since: u64, change: bool) -> Arg {
        for (n, i) in self.inputs.iter_mut().enumerate() {
            if let Input::Shared { id: x, change: c, .. } = i && *x == id {
                *c |= change;
                return Arg::In(n as u16);
            }
        }
        self.input(Input::Shared { id, since, change })
    }
    fn push(&mut self, c: Cmd) -> Arg {
        self.cmds.push(c);
        Arg::Out(self.cmds.len() as u16 - 1)
    }
    pub fn call(&mut self, package: &[u8; 32], module: &str, function: &str, types: Vec<Type>, args: Vec<Arg>) -> Arg {
        self.push(Cmd::Call { package: *package, module: module.into(), function: function.into(), types, args })
    }
    pub fn transfer(&mut self, what: Vec<Arg>, to: &[u8; 32]) {
        let to = self.address(to);
        self.push(Cmd::Transfer(what, to));
    }
    /// Takes these amounts out of a coin: result n is amount n.
    pub fn split(&mut self, coin: Arg, amounts: Vec<Arg>) -> Arg {
        self.push(Cmd::Split(coin, amounts))
    }
    pub fn merge(&mut self, into: Arg, coins: Vec<Arg>) {
        self.push(Cmd::Merge(into, coins));
    }
    pub fn commands(&self) -> usize {
        self.cmds.len()
    }

    /// The bytes a wallet signs (TransactionData, version 1). Without gas coins the fee comes from the wallet's address
    /// balance, and `once` (the epoch now and any number) keeps the transaction from running twice.
    pub fn bytes(&self, sender: &[u8; 32], gas: &[Ref], price: u64, budget: u64, once: Option<(u64, u32)>) -> Vec<u8> {
        let mut b = Bcs::default();
        b.raw(&[0, 0]).uleb(self.inputs.len());
        for i in &self.inputs {
            match i {
                Input::Pure(p) => { b.raw(&[0]).vec(p); }
                Input::Owned(r) => { b.raw(&[1, 0]); r.write(&mut b); }
                Input::Shared { id, since, change } => { b.raw(&[1, 1]).raw(id).u64(*since).raw(&[*change as u8]); }
                Input::Funds { most, coin } => {
                    b.raw(&[2, 0]).u64(*most).raw(&[0]);
                    coin.write(&mut b);
                    b.raw(&[0]);
                }
            }
        }
        b.uleb(self.cmds.len());
        for c in &self.cmds {
            match c {
                Cmd::Call { package, module, function, types, args: a } => {
                    b.raw(&[0]).raw(package).str(module).str(function).uleb(types.len());
                    types.iter().for_each(|t| t.write(&mut b));
                    args(&mut b, a);
                }
                Cmd::Transfer(what, to) => { b.raw(&[1]); args(&mut b, what); to.write(&mut b); }
                Cmd::Split(coin, amounts) => { b.raw(&[2]); coin.write(&mut b); args(&mut b, amounts); }
                Cmd::Merge(into, coins) => { b.raw(&[3]); into.write(&mut b); args(&mut b, coins); }
            }
        }
        b.raw(sender).uleb(gas.len());
        gas.iter().for_each(|r| r.write(&mut b));
        b.raw(sender).u64(price).u64(budget);
        match once {
            // Valid in this epoch and the next one, on mainnet only, with no clock times.
            Some((epoch, any)) => { b.raw(&[2, 1]).u64(epoch).raw(&[1]).u64(epoch + 1).raw(&[0, 0]).vec(&bs58::decode(MAINNET).into_vec().unwrap_or_default()).raw(&any.to_le_bytes()); }
            None => { b.raw(&[0]); }
        }
        b.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_id_of_a_field_is_the_chains() {
        // "abc" of RFC 7693 with 32 bytes out, more than one block, and a field of Cetus's table of positions.
        assert_eq!(hex(&blake2b(b"abc")), "0xbddd813c634239723171ef3fee98579b94964e3bb1cb3e427262c8c068d52319");
        assert_eq!(hex(&blake2b(b"")), "0x0e5751c026e543b2e8ab2eb06099daa1d1e5df47778f7787faab45cdf12fe3a8");
        let table = addr("0x858dace9b6058b2821785add787f0d9dbd5f8f0314d56beba68c3bffeeae4d7f").unwrap();
        let key = addr("0x0136b4c347b69bb8416ce4b375598c950678afd78283797842b2480a7b0ef5c6").unwrap();
        let id = field_id(&table, &key, &Type::parse("0x2::object::ID").unwrap());
        assert_eq!(hex(&id), "0x5db1624f1990105cf4bd23570274092a17a8f2e4437492f41e037d66a5358c38");
    }

    #[test]
    fn types_have_one_spelling() {
        let one = |s: &str| Type::parse(s).map(|t| t.to_string());
        let long = format!("0x{:0>64}::sui::SUI", 2);
        assert_eq!(one(&long).as_deref(), Some("0x2::sui::SUI"));
        assert_eq!(one("0x02::sui::SUI").as_deref(), Some("0x2::sui::SUI"));
        assert_eq!(one("0x6864A6f921804860930db6ddbe2e16acdf8504495ea7481637a1c8b9a8fe54b::cetus::CETUS").as_deref(), Some("0x06864a6f921804860930db6ddbe2e16acdf8504495ea7481637a1c8b9a8fe54b::cetus::CETUS"));
        assert_eq!(one("0x5::a::B<0x2::sui::SUI,vector<u8>>").as_deref(), Some("0x5::a::B<0x2::sui::SUI, vector<u8>>"));
        for bad in ["", "SUI", "0x2", "0x2::sui", "0x2::sui::", "0x2::sui::SUI::x", "2::sui::SUI", "0x::sui::SUI", "0xzz::sui::SUI", "0x2::a::B<", "0x2::a::B<>", "0x2::a::B<u8>>", "0x2::a b::C", "0x2::1a::C", &format!("0x{:0>65}::sui::SUI", 2)] {
            assert_eq!(one(bad), None, "{bad}");
        }
        let deep = "vector<".repeat(9) + "u8" + &">".repeat(9);
        assert_eq!(one(&deep), None);
    }

    #[test]
    fn same_inputs_are_one() {
        let mut t = Ptb::default();
        assert_eq!((t.u64(5), t.u64(5), t.u64(6)), (Arg::In(0), Arg::In(0), Arg::In(1)));
        let id = addr("0x6").unwrap();
        assert_eq!((t.shared(id, 1, false), t.shared(id, 1, true), t.shared(id, 1, false)), (Arg::In(2), Arg::In(2), Arg::In(2)));
        assert_eq!(t.inputs[2], Input::Shared { id, since: 1, change: true });
    }

    #[test]
    fn a_transfer_as_bytes() {
        // Split 1 out of the gas coin and send it to 0x2, from 0x1, no gas object, price 1000, budget 5.
        let mut t = Ptb::default();
        let n = t.u64(1);
        let c = t.split(Arg::Gas, vec![n]);
        t.transfer(vec![c.nth(0)], &addr("0x2").unwrap());
        let b = t.bytes(&addr("0x1").unwrap(), &[], 1000, 5, None);
        let mut want = vec![0, 0, 2, 0, 8, 1, 0, 0, 0, 0, 0, 0, 0, 0, 32];
        want.extend(addr("0x2").unwrap());
        want.extend([2, 2, 0, 1, 1, 0, 0, 1, 1, 3, 0, 0, 0, 0, 1, 1, 0]);
        want.extend(addr("0x1").unwrap());
        want.push(0);
        want.extend(addr("0x1").unwrap());
        want.extend(1000u64.to_le_bytes());
        want.extend(5u64.to_le_bytes());
        want.push(0);
        assert_eq!(b, want);
        // Paid from the address balance: the same but for its end.
        let c = t.bytes(&addr("0x1").unwrap(), &[], 1000, 5, Some((7, 9)));
        want.pop();
        want.extend([2, 1, 7, 0, 0, 0, 0, 0, 0, 0, 1, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 32]);
        assert_eq!((&c[..want.len()], c.len()), (&want[..], want.len() + 32 + 4));
        assert_eq!(c[c.len() - 4..], [9, 0, 0, 0]);
    }
}
