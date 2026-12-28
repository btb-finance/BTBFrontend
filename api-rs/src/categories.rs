//! Pool categories that can be told honestly: `category` of top_pools and search_pools. Which coin a token is comes
//! from its contract address in the written list below, never from its symbol, which anybody can copy.
//!
//! There is no "trending": only the volume of the last day is kept, so nothing says what is usual for a pool.

use crate::pools::Pool;
use crate::tools::ToolError;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

/// What a coin follows the price of.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Follows { Btc, Eth, Sol, Bnb, Usd, Eur, Gold, Hype, Avax, Pol, Sui }
use Follows::*;

const SOLANA: i64 = -1;
const SUI: i64 = -2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Category { Stablecoins, BlueChip, Correlated, New }

pub const NAMES: [&str; 4] = ["stablecoins", "blue_chip", "correlated", "new"];
/// A pool is new for this long after it was created.
const NEW_DAYS: i64 = 30;

impl Category {
    pub fn parse(s: &str) -> Result<Category, ToolError> {
        Ok(match s.trim().to_lowercase().replace(['-', ' '], "_").as_str() {
            "stablecoins" => Category::Stablecoins,
            "blue_chip" => Category::BlueChip,
            "correlated" => Category::Correlated,
            "new" => Category::New,
            _ => return Err(ToolError(format!("category must be one of: {}", NAMES.join(", ")))),
        })
    }

    pub fn name(self) -> &'static str {
        NAMES[self as usize]
    }

    /// One line that says what is in it, given with every answer.
    pub fn definition(self) -> &'static str {
        match self {
            Category::Stablecoins => "Both coins are US dollar stablecoins, told by their symbols. The same as stableOnly.",
            Category::BlueChip => "Both coins are BTC, ETH, SOL, BNB, USDC or USDT, or a well known wrapped or staked form of one, matched by contract address. Large does not mean safe.",
            Category::Correlated => "Both coins follow the same price: a coin and its wrapped or staked form, or two stablecoins of one currency, matched by contract address. Such prices can still drift apart.",
            Category::New => "The pool was created in the last 30 days. Pools whose creation date is not known are left out.",
        }
    }

    pub fn holds(self, p: &Pool, now: i64) -> bool {
        match self {
            Category::Stablecoins => p.stable(),
            Category::BlueChip => coins(p).is_some_and(|c| c.iter().all(|x| x.1)),
            Category::Correlated => coins(p).is_some_and(|c| c[0].0 == c[1].0),
            Category::New => p.created_at.is_some_and(|t| t <= now as f64 + 3600.0 && now as f64 - t <= (NEW_DAYS * 86_400) as f64),
        }
    }

    pub fn told(self) -> Value {
        json!({ "name": self.name(), "definition": self.definition() })
    }
}

/// An address as the list is keyed: Solana's as written, others in small letters, Sui's without leading zeros.
fn plain(chain: i64, addr: &str) -> String {
    if chain == SOLANA {
        return addr.to_string();
    }
    let a = addr.trim().to_lowercase();
    match a.strip_prefix("0x").and_then(|x| x.split_once("::")) {
        Some((id, rest)) if chain == SUI => format!("0x{}::{rest}", id.trim_start_matches('0')),
        _ => a,
    }
}

fn chain_of(p: &Pool) -> Option<i64> {
    match p.chain.to_lowercase().as_str() {
        "solana" => Some(SOLANA),
        "sui" => Some(SUI),
        _ => crate::pools::chain_id_of(p),
    }
}

/// What a token follows, and whether it is one of the large coins or a well known form of one.
fn coin(chain: i64, addr: &str) -> Option<(Follows, bool)> {
    static AT: LazyLock<HashMap<(i64, String), (Follows, bool)>> = LazyLock::new(|| {
        COINS.iter().flat_map(|(f, large, at)| at.iter().flat_map(move |(chains, a)| chains.iter().map(move |c| ((*c, plain(*c, a)), (*f, *large))))).collect()
    });
    AT.get(&(chain, plain(chain, addr))).copied()
}

/// Both coins of a pool. None when one is not on the list, or the pool does not hold exactly two.
fn coins(p: &Pool) -> Option<[(Follows, bool); 2]> {
    let c = chain_of(p)?;
    match p.tokens() {
        [a, b] => Some([coin(c, a)?, coin(c, b)?]),
        _ => None,
    }
}

/// Both coins are known by contract address: on one of the two lists below, in the registry of protocols, or a real world asset.
pub fn known_coins(p: &Pool) -> bool {
    let Some(c) = chain_of(p) else { return false };
    static OTHER: LazyLock<HashSet<(i64, String)>> = LazyLock::new(|| OTHERS.iter().flat_map(|(chains, a)| chains.iter().map(|c| (*c, plain(*c, a)))).collect());
    let known = |a: &String| coin(c, a).is_some() || OTHER.contains(&(c, plain(c, a))) || c > 0 && crate::pools::official_token(Some(c), a) || crate::rwa::match_token(Some(a), "").is_some();
    p.tokens().len() == 2 && p.tokens().iter().all(known)
}

/// (what it follows, one of the large coins or a well known form of one, (chain ids, address)). -1 is Solana, -2 Sui.
/// The zero address is the chain's own coin inside a Uniswap V4 pool. Addresses were taken from CoinGecko's list of coins
/// by coin id on 2026-12-27, looked through by hand, and the EVM ones asked for their symbol on the chain. Coins restaked elsewhere follow the price but are not large.
#[rustfmt::skip]
const COINS: &[(Follows, bool, &[(&[i64], &str)])] = &[
    // btc.b
    (Btc, true, &[(&[43114], "0x152b9d0fdc40c096757f570a51e494bd4b943e50")]),
    // btcb
    (Btc, true, &[(&[56], "0x7130d2a12b9bcbfae4f2634d864a1ee1ce3ead9c")]),
    // cbbtc
    (Btc, true, &[(&[1, 8453, 42161], "0xcbb7c0000ab88b473b1f5afd9ef808440eed33bf"), (&[-1], "cbbtcf3aa214zXHbiAZQwf4122FBYbraNdFqgw4iMij"), (&[143], "0xd18b7ec58cdf4876f6afebd3ed1730e4ce10414b"), (&[4663], "0xcec185eb182c47d1ba1efc84e6959e18cd620be4")]),
    // cirbtc
    (Btc, true, &[(&[1], "0x72dfb2e44f59c5ad2bafe84314e5b99a7cd5075e"), (&[5042], "0x171a4217b86a807a64eb94757db6849fb4bdbaa0")]),
    // tbtc
    (Btc, true, &[(&[1], "0x18084fba666a33d37592fa2633fd49a74dd93a88"), (&[137, 8453], "0x236aa50979d5f3de3bd1eeb40e81137f22ab794b"), (&[10, 42161], "0x6c84a8f1c29108f47a79964b5fe888d4f4d0de40"), (&[-2], "0x77045f1b9f811a7a8fb9ebd085b5b0c55c5cb0d1520ff55f7037f89b5da9f5f1::tbtc::tbtc"), (&[-1], "6DNSN2BJsaPFdFFc1zP37kkeNe4Usc1Sqkzr9C9vPWcU")]),
    // ubtc
    (Btc, true, &[(&[999], "0x9fdbda0a5e284c32744d2f17ee5c74b284993463")]),
    // wbtc
    (Btc, true, &[(&[1], "0x2260fac5e5542a773aa44fbcfedf7c193bc2c599"), (&[10], "0x68f180fcce6836688e9084f035309e29bf0a2095"), (&[56, 130, 143, 8453, 43114], "0x0555e30da8f98308edb960aa94c0db47230d2b9c"), (&[-1], "5XZw2LKTyrfvfiskJ78AMpackRjPcyCif1WhUsPDuVqQ"), (&[-2], "0x0041f9f9344cac094454cd574e333c4fdb132d7bcc9379bcd4aab485b2a63942::wbtc::wbtc"), (&[42161], "0x2f2a2543b76a4166549f7aab2e75bef0aefc5b0f"), (&[137], "0x1bfd67037b42cf73acf2047067bd4f2c47d9bfd6"), (&[130], "0x927b51f251480a681271180da4de28d44ec4afb8"), (&[-2], "0xaafb102dd0902f5055cadecd687fb5b71ca82ef0e0285d90afde828ec58ca96b::btc::btc"), (&[-1], "3NZ9JMVBmGAqocybic2c7LQCJScmgsAZ6vQqTDzcqmJh")]),
    // xbtc
    (Btc, true, &[(&[-1], "CtzPWv73Sn1dMGVU3ZtLv9yWSyUAanBni19YWDaznnkn"), (&[196], "0xb7c00000bcdeef966b20b3d884b98e64d2b06b4f"), (&[-2], "0x876a4b7bce8aeaef60464c11f4026903e9afacab79b9b142686158aa86560b50::xbtc::xbtc")]),
    // lbtc
    (Btc, false, &[(&[1], "0x8236a87084f8b84306f72007f36f2618a5634494"), (&[-1], "LBTCgU4b3wsFKsPwBn1rRZDx5DoFutM6RPiEt1TPDsY"), (&[56, 8453], "0xecac9c5f704e954931349da37f60e39f515c11c1"), (&[-2], "0x3e8e9423d80e1774a7ca128fccd8bf5f1f7753be658c5e645929037f7c819040::lbtc::lbtc")]),
    // cbeth
    (Eth, true, &[(&[1], "0xbe9895146f7af43049ca1c1ae358b0541ea49704"), (&[8453], "0x2ae3f1ec7f1f5012cfeab0185bfc7aa3cf0dec22"), (&[10], "0xaddb6a0412de1ba0f936dcaeb8aaa24578dcf3b2"), (&[42161], "0x1debd73e752beaf79865fd6446b0c970eae7732f")]),
    // eth
    (Eth, true, &[(&[-1], "7vfCXTUXx5WJV5JADk17DUJ4ksgau7utNKj4b963voxs"), (&[137], "0x11cd37bb86f65419713f30673a480ea33c826872"), (&[-2], "0xaf8cd5edc19c4512f4259f0bee101a40d41ebed738ade5874359610ef8eeced5::coin::coin"), (&[56], "0x4db5a66e937a9f4473fa95b1caf1d1e1d62e29ea"), (&[43114], "0x8b82a291f83ca07af22120aba21632088fc92931"), (&[1, 10, 130, 4663, 8453, 42161, 57073], "0x0000000000000000000000000000000000000000")]),
    // reth
    (Eth, true, &[(&[1], "0xae78736cd615f374d3085123a210448e74fc6393"), (&[42161], "0xec70dcb4a1efa46b8f2d97c310c9c4790ba5ffa8"), (&[10], "0x9bcef72be871e61ed4fbbc7630889bee758eb81d"), (&[8453], "0xb6fe221fe9eef5aba221c348ba20a1bf5e73624c"), (&[130], "0x94cac393f3444cef63a651ffc18497e7e8bd036a"), (&[137], "0x0266f4f08d82372cf0fcbccc0ff74309089c74d1")]),
    // steth
    (Eth, true, &[(&[1], "0xae7ab96520de3a18e5e111b5eaab095312d7fe84")]),
    // ueth
    (Eth, true, &[(&[999], "0xbe6727b535545c67d5caa73dea54865b92cf7907")]),
    // wbeth
    (Eth, true, &[(&[1, 56], "0xa2e3356610840701bdf5611a53974510ae27e2e1")]),
    // weth
    (Eth, true, &[(&[1], "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2"), (&[42161], "0x82af49447d8a07e3bd95bd0d56f35241523fbab1"), (&[5042], "0x128cc466b61f542da60c70e3aa11c10e19b84edb"), (&[43114], "0x49d5c2bdffac6ce2bfdb6640f4f80f226bc10bab"), (&[56], "0x2170ed0880ac9a755fd29b2688956bd959f933f8"), (&[196], "0x5a77f1443d16ee5761d310e38b62f77f726bc71c"), (&[10, 130, 8453, 57073], "0x4200000000000000000000000000000000000006"), (&[137], "0x7ceb23fd6bc0add59e62ac25578270cff1b9f619"), (&[143], "0xee8c0e9f1bffb4eb878d8f15f368a02a35481242"), (&[4663], "0x0bd7d308f8e1639fab988df18a8011f41eacad73")]),
    // wsteth
    (Eth, true, &[(&[1], "0x7f39c581f595b53c5cb19bd0b3f8da6c935e2ca0"), (&[130], "0xc02fe7317d4eb8753a02c35fe019786854a92001"), (&[143], "0x10aeaf63194db8d453d4d85a06e5efe1dd0b5417"), (&[42161], "0x5979d7b546e38e414f7e9822514be443a4800529"), (&[137], "0x03b54a6e9a984069379fae1a4fc4dbae93b3bccd"), (&[8453], "0xc1cba3fcea344f92d9239c08c0568f6f2f0ee452"), (&[10], "0x1f32b1c2345538c0c6f582fcb022739c4a194ebb"), (&[56], "0x26c5e01524d2e6280a48f2c50ff6de7e52e9611c")]),
    // xeth
    (Eth, true, &[(&[196], "0xe7b000003a45145decf8a28fc755ad5ec5ea025a")]),
    // ezeth
    (Eth, false, &[(&[1], "0xbf5495efe5db9ce00f80364c8b423567e58d2110"), (&[56, 130, 8453, 42161, 57073], "0x2416092f143378750bb29b79ed961ab195cceea5")]),
    // frxeth
    (Eth, false, &[(&[1], "0x5e8422345238f34275888049021821e8e08caa1f"), (&[10], "0x6806411765af15bddd26f8f544a34cc40cb9838b"), (&[42161], "0x178412e79c25968a32e89b11f63b33f733770c2a"), (&[56], "0x64048a7eecf3a2f1ba9e144aac3d7db6e58f555e"), (&[137], "0xee327f889d5947c1dc1934bb208a1e792f953e96")]),
    // meth
    (Eth, false, &[(&[1], "0xd5f7838f5c461feff7fe49ea5ebaf7728bb0adfa")]),
    // oseth
    (Eth, false, &[(&[1], "0xf1c9acdc66974dfb6decb12aa385b9cd01190e38"), (&[42161], "0xf7d4e7273e5015c96728a6b02f31c505ee184603")]),
    // rseth
    (Eth, false, &[(&[1], "0xa1290d69c65a6fe4df752f95823fae25cb99e5a7"), (&[10, 42161], "0x4186bfc76e2e237523cbc30fd220fe055156b41f"), (&[43114], "0xc430c78da6e4af49bd115f0329d154bb135f1363"), (&[130, 57073], "0xc3eacf0612346366db554c991d7858716db09f58"), (&[8453], "0x1bc71130a0e39942a7658878169764bbd8a45993"), (&[196], "0x1b3a9a689ba7555f9d7984d7ad4025574ed5a0f9")]),
    // sfrxeth
    (Eth, false, &[(&[1], "0xac3e018457b222d93114458476f3e3416abbe38f"), (&[10], "0x484c2d6e3cdd945a8b2df735e079178c1036578c"), (&[42161], "0x95ab45875cffdba1e5f451b950bc2e42c0053f39"), (&[56], "0x3cd55356433c89e50dc51ab07ee0fa0a95623d53"), (&[137], "0x6d1fdbb266fcc09a16a22016369210a15bb95761")]),
    // weeth
    (Eth, false, &[(&[1], "0xcd5fe23c85820f7b72d0926fc9b05b43e359b7ee"), (&[10], "0x5a7facb970d094b6c7ff1df0ea68d99e6e73cbff"), (&[143, 999, 43114, 57073], "0xa3d68b74bf0528fdd07263c60d6488749044914b"), (&[56, 8453], "0x04c0599ae5a44757c0af6f9ec3b93da8976c150a"), (&[130], "0x7dcc39b4d1c53cb31e1abc0e358b43987fef80f7")]),
    // bnsol
    (Sol, true, &[(&[-1], "BNso1VUJnh4zcfpZa6986Ea66P6TCp59hvtNJ8b1X85")]),
    // bsol
    (Sol, true, &[(&[-1], "bSo13r4TkiE4KumL71LsHTPpL2euBYLFx6h9HP3piy1")]),
    // jitosol
    (Sol, true, &[(&[-1], "J1toso1uCk3RLmjorhTtrVwY9HJ7X8V9yYac6Y7kGCPn"), (&[8453], "0x97be14dd8f994a5364573bc035d85309e7cb34de")]),
    // jupsol
    (Sol, true, &[(&[-1], "jupSoLaHXQiZZTSfEWMTRRgpnyFm8f6sZdosWBjx93v")]),
    // msol
    (Sol, true, &[(&[-1], "mSoLzYCxHdYgdzU16g5QSh3i5K3z3KZK7ytfqcJm7So")]),
    // psol
    (Sol, true, &[(&[-1], "pSo1f9nQXWgXibFtKf7NWYxb5enAM4qfP6UJSiXRQfL")]),
    // sol
    (Sol, true, &[(&[8453], "0x311935cd80b76769bf2ecc9d8ab7635b2139cf82"), (&[56], "0x570a5d26f7765ecb712c0924e4de545b89fd43df"), (&[-1], "11111111111111111111111111111111")]),
    // usol
    (Sol, true, &[(&[999], "0x068f321fa8fb9f0d135f290ef6a3e2813e1c8a29")]),
    // wsol
    (Sol, true, &[(&[-1], "So11111111111111111111111111111111111111112")]),
    // xsol
    (Sol, true, &[(&[196], "0x505000008de8748dbd4422ff4687a4fc9beba15b")]),
    // bbsol
    (Sol, false, &[(&[-1], "Bybit2vBJGhPF52GBdNaQfUJ6ZpThSgHBobjWZpLPb4B")]),
    // dsol
    (Sol, false, &[(&[-1], "Dso1bDeDjCQxTrWHqUUi63oBvV7Mdm6WaobLbQ7gnPQ")]),
    // hsol
    (Sol, false, &[(&[-1], "he1iusmfkpAdwvxLNGV8Y1iSbj4rUy6yMhEA3fotn9A")]),
    // wsol
    (Sol, false, &[(&[8453], "0x1c61629598e4a901136a81bc138e5828dc150d67")]),
    // bnb
    (Bnb, true, &[(&[56], "0x0000000000000000000000000000000000000000")]),
    // slisbnb
    (Bnb, true, &[(&[56], "0xb0b84d294e0c75a6abe60171b70edeb2efd14a1b")]),
    // wbnb
    (Bnb, true, &[(&[56], "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c")]),
    // ankrbnb
    (Bnb, false, &[(&[56], "0x52f24a5e03aee338da5fd9df68d2b6fae1178827")]),
    // bnbx
    (Bnb, false, &[(&[56], "0x1bdd3cf7f79cfb8edbb955f20ad99211551ba275")]),
    // bsc-usd
    (Usd, true, &[(&[56], "0x55d398326f99059ff775485246999027b3197955")]),
    // sbusdt
    (Usd, true, &[(&[-2], "0x375f70cf2ae4c00bf37117d0c85a2c71545e6ee05c4a5c7d282cd66a4504b068::usdt::usdt")]),
    // usdbc
    (Usd, true, &[(&[8453], "0xd9aaec86b65d86f6a7b5b1b0c42ffa531710b6ca")]),
    // usdc
    (Usd, true, &[(&[1], "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48"), (&[5042], "0x3600000000000000000000000000000000000000"), (&[43114], "0xb97ef9ef8734c71904d8002f8b6bc66dd9c48a6e"), (&[10], "0x0b2c639c533813f4aa9d7837caf62653d097ff85"), (&[42161], "0xaf88d065e77c8cc2239327c5edb3a432268e5831"), (&[143], "0x754704bc059f8c67012fed69bc8a327a5aafb603"), (&[196], "0xb6ceceab302e2e4948951ee7843fc24e92933061"), (&[137], "0x3c499c542cef5e3811e1192ce70d8cc03d5c3359"), (&[8453], "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913"), (&[-2], "0xdba34672e30cb065b1f93e3ab55318768fd6fef66c15942c9f7cb846e2f900e7::usdc::usdc"), (&[-1], "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"), (&[57073], "0x2d270e6886d130d724215a266106e6832161eaed"), (&[130], "0x078d782b760474a361dda0af3839290b0ef57ad6"), (&[999], "0xb88339cb7199b77e23db6e890353e22632ba630f"), (&[56], "0x8ac76a51cc950d9822d68b83fe1ad97b32cd580d"), (&[5042], "0x0000000000000000000000000000000000000000")]),
    // usdc.e
    (Usd, true, &[(&[10], "0x7f5c764cbc14f9669b88837ca1490cca17c31607"), (&[137], "0x2791bca1f2de4661ed88a30c99a7a9449aa84174"), (&[43114], "0xa7d7079b0fead91f3e65f86e8915cb59c1a4c664"), (&[57073], "0xf1815bd50389c46847f0bda824ec8da914045d14"), (&[42161], "0xff970a61a04b1ca14834a43f5de4533ebddb5cc8")]),
    // usdt
    (Usd, true, &[(&[1], "0xdac17f958d2ee523a2206206994597c13d831ec7"), (&[-1], "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB"), (&[43114], "0x9702230a8ea53601f5cd2dc00fdbc13d4df4a8c7"), (&[10], "0x94b008aa00579c1307b0ef2c499ad98a8ce58e58"), (&[8453], "0xfde4c96c8593536e31f229ea8f37b2ada2699bb2"), (&[196], "0x1e4a5963abfd975d8c9021ce480b42188849d41d"), (&[130], "0x588ce4f028d8e7b53b687865d6a67b3a54c75518")]),
    // usdt0
    (Usd, true, &[(&[8453], "0x102d758f688a4c1c5a80b116bd945d4455460282"), (&[57073], "0x0200c29006150606b650577bbe7b6248f58470c1"), (&[137], "0xc2132d05d31c914a87c6611c10748aeb04b58e8f"), (&[130], "0x9151434b16b9763660705744891fa906f660ecc5"), (&[196], "0x779ded0c9e1022225f8e0630b35a9b54be713736"), (&[999], "0xb8ce59fc3717ada4c02eadf9682a9e934f625ebb"), (&[143], "0xe7cd86e13ac4309349f30b3435a9d337750fc82d"), (&[10], "0x01bff41798a0bcf287b996046ca68b395dbc1071"), (&[42161], "0xfd086bc7cd5c481dcc9c85ebe478a1c0b69fcbb9")]),
    // usdte
    (Usd, true, &[(&[43114], "0xc7198437980c041c805a1edcba50c1ce5db95118")]),
    // ausd
    (Usd, false, &[(&[1, 56, 137, 143, 8453, 42161, 43114], "0x00000000efe302beaa2b3e6e1b18d08d69a9012a"), (&[-2], "0x2053d08c1e2bd02791056171aab0fd12bd7cd7efad2ab8f6b9c8902f14df2ff2::ausd::ausd"), (&[-1], "AUSD1jCcCyPLybk1YnvPWsHQSrZ46dxwoMniN4N2UEB9")]),
    // crvusd
    (Usd, false, &[(&[1], "0xf939e0a03fb07f59a73314e73794be0e57ac1b4e"), (&[10], "0xc52d7f23a2e460248db6ee192cb23dd12bddcbf6"), (&[137], "0xc4ce1d6f5d98d65ee25cf85e9f2e9dcfee6cb5d6"), (&[56], "0xe2fb3f127f5450dee44afe054385d74c392bdef4"), (&[42161], "0x498bf2b1e120fed3ad3d42ea2165e9b73f99c1e5"), (&[8453], "0x417ac0e078398c154edfadd9ef675d30be60af93")]),
    // dai
    (Usd, false, &[(&[43114], "0xd586e7f844cea2f87f50152665bcbc2c279d8d70"), (&[1], "0x6b175474e89094c44da98b954eedeac495271d0f"), (&[8453], "0x50c5725949a6f0c72e6c4a641f24049a917db0cb"), (&[10, 42161], "0xda10009cbd5d07dd0cecc66161fc93d7c9000da1"), (&[137], "0x8f3cf7ad23cd3cadbd9735aff958023239c6a063")]),
    // dola
    (Usd, false, &[(&[1], "0x865377367054516e17014ccded1e7d814edc9ce4"), (&[8453], "0x4621b7a9c75199271f773ebd9a499dbd165c3191"), (&[56], "0x2f29bc0ffaf9bff337b31cbe6cb5fb3bf12e5840"), (&[42161], "0x6a7661795c374c0bfc635934efaddff3a7ee23b6"), (&[10], "0x8ae125e8653821e851f12a49f7765db9a9ce7384")]),
    // fdusd
    (Usd, false, &[(&[1, 56], "0xc5f0f7b66764f6ec8c8dff7ba683102295e16409"), (&[-1], "9zNQRsGLjNKwCUU5Gq5LR8beUCPzQMVMqKAi3SSZh54u"), (&[-2], "0xf16e6b723f242ec745dfd7634ad072c42d5c1d9ac9d62a39c381303eaa57693a::fdusd::fdusd"), (&[42161], "0x93c9932e4afa59201f0b5e63f7d816516f1669fe")]),
    // frxusd
    (Usd, false, &[(&[1], "0xcacd6fd266af91b8aed52accc382b4e165586e29"), (&[10, 56, 130, 137, 196, 42161, 43114, 57073], "0x80eede496655fb9047dd39d9f418d5483ed600df"), (&[-1], "GzX1ireZDU865FiMaKrdVB1H6AE8LAqWYCg6chrMrfBw"), (&[8453], "0xe5020a6d073a794b6e7f05678707de47986fb0b6")]),
    // gho
    (Usd, false, &[(&[1], "0x40d16fc0246ad3160ccc09b8d0d3a2cd28ae6c2f"), (&[8453], "0x6bb7a212910682dcfdbd5bcbb3e28fb4e8da10ee"), (&[143, 43114, 57073], "0xfc421ad3c883bf9e7c4f42de845c4e4405799e73"), (&[42161], "0x7dff72693f6a4149b17e7c6314655f6a9f7c8b33")]),
    // jupusd
    (Usd, false, &[(&[-1], "JuprjznTrTSp2UFa3ZBUFgwdAmtZCq4MQCwysN55USD")]),
    // lusd
    (Usd, false, &[(&[1], "0x5f98805a4e8be255a32880fdec7f6728c6568ba0"), (&[42161], "0x93b346b6bc2548da6a1e7d98e9a421b42541425b"), (&[10], "0xc40f949f8a4e094d1b49a23ea9241d289b7b2819"), (&[8453], "0x368181499736d0c0cc614dbb145e2ec1ac86b8c6"), (&[137], "0x23001f892c0c82b79303edc9b9033cd190bb21c7")]),
    // pyusd
    (Usd, false, &[(&[1], "0x6c3ea9036406852006290770bedfcaba0e23a0e8"), (&[57073], "0x142cdc44890978b506e745bb3bd11607b7f7faef"), (&[-1], "2b1kV6DkPAnxd5ixfnxCpjxmKwqjjaYmCZfHsFu24GXo"), (&[137], "0x99af3eea856556646c98c8b9b2548fe815240750"), (&[196], "0x87b4a8176b3df6b71e26cc095edcaf4db07506b4"), (&[42161], "0x46850ad61c2b7d64d08c9c754f45254596696984")]),
    // rlusd
    (Usd, false, &[(&[10, 130, 4663, 8453, 57073], "0x8d58c0c60b8d6b88fa98b291a646db34d0f98258"), (&[1], "0x8292bb45bf1ee4d140127049757c2e0ff06317ed")]),
    // tusd
    (Usd, false, &[(&[1], "0x0000000000085d4780b73119b644ae5ecd22b376"), (&[43114], "0x1c20e891bab6b1727d14da358fae2984ed9b59eb"), (&[56], "0x40af3827f39d0eacbf4a168f8d4ee67c121d11c9")]),
    // u
    (Usd, false, &[(&[1, 56, 4663], "0xce24439f2d9c6a2289f741120fe202248b666666")]),
    // usat
    (Usd, false, &[(&[1], "0x07041776f5007aca2a54844f50503a18a72a8b68"), (&[43114], "0x9a5926fd88f747c357738b1e82afb46ab80f0a6b")]),
    // usd1
    (Usd, false, &[(&[1, 56], "0x8d0d000ee44948fc98c9b98a4fa4921476f08b0d"), (&[143], "0x111111d2bf19e43c34263401e0cad979ed1cdb61"), (&[-1], "USD1ttGY1N17NEEHLmELoaybftRBUSErhqYiQzvEmuB")]),
    // usde
    (Usd, false, &[(&[1], "0x4c9edd5852cd905f086c759e8383e09bff1e68b3"), (&[10, 56, 143, 196, 999, 4663, 8453, 42161, 43114], "0x5d3a1ff2b6bab83b63cd9ad0787074081a52ef34"), (&[-1], "DEkqHyPN7GMRJ5cArtQFAWefqbZb33Hyf6s5iCwjEonT")]),
    // usdg
    (Usd, false, &[(&[-1], "2u1tszSeqZ3qBWF3uNGPFc8TzMk2tdiwknnRMWGWjGWH"), (&[196], "0x4ae46a509f6b1d9056937ba4500cb143933d2dc8"), (&[1, 57073], "0xe343167631d89b6ffc58b88d6b7fb0228795491d"), (&[42161], "0x004b506865409877c9fa29bfb1eba929984b9bbc"), (&[4663], "0x5fc5360d0400a0fd4f2af552add042d716f1d168")]),
    // usds
    (Usd, false, &[(&[1], "0xdc035d45d973e3ec169d2276ddab16f1e407384f"), (&[-1], "USDSwr9ApdHk5bvJKMjzff41FfuX8bSxdKcR81vTwcA"), (&[8453], "0x820c137fa70c8691f0e44dc420a5e53c168921dc"), (&[42161], "0x6491c05a82219b8d1479057361ff1654749b876b")]),
    // eura
    (Eur, false, &[(&[1], "0x1a7e4e63778b4f12a199c062f3efdd288afcbce8"), (&[42161], "0xfa5ed56a203466cbbc2430a43c66b9d8723528e7"), (&[56], "0x12f31b73d812c6bb0d735a218c086d44d5fe5f89"), (&[8453], "0xa61beb4a3d02decb01039e378237032b351125b4"), (&[137], "0xe0b52e49357fd4daf2c15e02058dce6bc0057db4")]),
    // eurc
    (Eur, false, &[(&[1], "0x1abaea1f7c830bd89acc67ec4af516284b1bc33c"), (&[5042], "0xbef5f6d51cb62b58e6a8f77868681825c6fe21c1"), (&[57073], "0x7956db5b0e49d12cf9f1216bbb8f60e2d719a63f"), (&[-1], "HzwqbKZw8HxMN6bF2yFZNrht3c2iXXzpKcFu7uBEDKtr"), (&[43114], "0xc891eb4cbdeff6e073e859e987815ed1505c2acd"), (&[8453], "0x60a3e35cc302bfa44cb288bc5a4f316fdb1adb42"), (&[10], "0xdcb612005417dc906ff72c87df732e5a90d49e11")]),
    // eure
    (Eur, false, &[(&[1], "0x3231cb76718cdef2155fc47b5286d82e6eda273f"), (&[137], "0x18ec0a6e18e5bc3784fdd3a3634b31245ab704f6"), (&[1], "0x39b8b6385416f4ca36a20319f70d28621895279d"), (&[137], "0xe0aea583266584dafbb3f9c3211d5588c73fea8d"), (&[42161], "0x0c06ccf38114ddfc35e07427b9424adcca9f44f8")]),
    // euri
    (Eur, false, &[(&[1, 56], "0x9d1a7a3191102e9f900faa10540837ba84dcbae7")]),
    // europ
    (Eur, false, &[(&[1, 137], "0x888883b5f5d21fb10dfeb70e8f9722b9fb0e5e51"), (&[43114], "0x8835a2f66a7aaccb297cb985831a616b75e2e16c"), (&[-1], "euro5sNHrZC2wu2RoLvy6xxoVMc3Qnd1vjxoWf4MftA")]),
    // eurq
    (Eur, false, &[(&[1], "0x8df723295214ea6f21026eeeb4382d475f146f9f"), (&[137], "0xd571edb2ef29df10fcd6200fd6d0ed2389983db3")]),
    // eurs
    (Eur, false, &[(&[1], "0xdb25f211ab05b1c97d595516f45794528a807ad8"), (&[137], "0xe111178a87a3bff0c8d18decba5798827539ae99")]),
    // paxg
    (Gold, false, &[(&[1], "0x45804880de22913dafe09f4980848ece6ecbaf78"), (&[8453], "0xe904aea5e1b110c9174728fa2effc8aed19e98ef"), (&[-1], "5GgRAEmv8ZxF2PR5hY72Qs5x1bnQ6UK2RbTPoqJ3wSwW")]),
    // xaut
    (Gold, false, &[(&[1], "0x68749665ff8d2d112fa859aa293f07a622782f38")]),
    // xaut0
    (Gold, false, &[(&[999], "0xf4d9235269a96aadafc9adae454a0618ebe37949"), (&[143], "0x01bff41798a0bcf287b996046ca68b395dbc1071"), (&[56], "0x21caef8a43163eea865baee23b9c2e327696a3bf"), (&[137], "0xf1815bd50389c46847f0bda824ec8da914045d14"), (&[43114], "0x2775d5105276781b4b85ba6ea6a6653beed1dd32"), (&[42161], "0x40461291347e1ecbb09499f3371d3f17f10d7159"), (&[57073], "0xf50258d3c1dd88946c567920b986a12e65b50dac"), (&[-1], "AymATz4TCL9sWNEEV9Kvyz45CHVhDZ6kUgjTJPzLpU9P")]),
    // hype
    (Hype, false, &[(&[130, 8453], "0x15d0e0c55a3e7ee67152ad7e89acf164253ff68d"), (&[-1], "98sMhvDwXj1RQi5c5Mndm3vPe9cBqPrbLaufMXFNMh5g"), (&[999], "0x0000000000000000000000000000000000000000")]),
    // khype
    (Hype, false, &[(&[999], "0xfd739d4e423301ce9385c1fb8850539d657c296d")]),
    // sthype
    (Hype, false, &[(&[999], "0xffaa4a3d97fe9107cef8a3f48c069f577ff76cc1")]),
    // whype
    (Hype, false, &[(&[999], "0x5555555555555555555555555555555555555555")]),
    // avax
    (Avax, false, &[(&[43114], "0x0000000000000000000000000000000000000000")]),
    // savax
    (Avax, false, &[(&[43114], "0x2b2c81e08f1af8835a78bb2a90ae924ace0ea4be")]),
    // wavax
    (Avax, false, &[(&[43114], "0xb31f66aa3c1e785363f0875a1b74e27b85fd66c7")]),
    // maticx
    (Pol, false, &[(&[1], "0xf03a7eb46d01d9ecaa104558c732cf82f6b6b645"), (&[137], "0xfa68fb4628dff1028cfec22b4162fccd0d45efb6")]),
    // pol
    (Pol, false, &[(&[1], "0x455e53cbb86018ac2b8092fdcd39d8444affc3f6"), (&[137], "0x0000000000000000000000000000000000001010"), (&[137], "0x0000000000000000000000000000000000000000")]),
    // stmatic
    (Pol, false, &[(&[1], "0x9ee91f9f426fa633d227f7a9b000e28b9dfd8599"), (&[137], "0x3a58a54c066fdc0f2d55fc9c89f0415c92ebf3c4")]),
    // wpol
    (Pol, false, &[(&[137], "0x0d500b1d8e8ef31e21c99d1db9a6444d3adf1270")]),
    // hasui
    (Sui, false, &[(&[-2], "0xbde4ba4c2e274a60ce15c1cfff9e5c42e41654ac8b6d906a57efa4bd3c29f47d::hasui::hasui")]),
    // sui
    (Sui, false, &[(&[-2], "0x0000000000000000000000000000000000000000000000000000000000000002::sui::sui")]),
    // bold
    (Usd, false, &[(&[1], "0x6440f144b7e50d6a8439336510312d2f54beb01d"), (&[10, 8453], "0x03569cc076654f82679c4ba2124d64774781b01d")]),
    // cbhype
    (Hype, false, &[(&[8453], "0xb200000000000000000000451d033a5000cb479e")]),
];

/// Other well known coins, only for `known_coins`: their pools are in no price group. Same source and day as above.
#[rustfmt::skip]
const OTHERS: &[(&[i64], &str)] = &[
    // uni
    (&[1], "0x1f9840a85d5af5bf1d1762f925bdaddc4201f984"), (&[4663], "0xf177d86a28b520e3e396e4f3b96cd8e72d7dabd8"), (&[43114], "0x8ebaf22b6f053dffeaf46f4dd9efa95d89ba8580"), (&[10], "0x6fd9d7ad17242c41f7131d257212c54a0e816691"), (&[42161], "0xfa7f8980b0f1e64a2062791cc3b0871572f1f7f0"), (&[56, 137], "0x06e8bde95be4ce5cb1134bd47ad18a79ffb35822"), (&[130], "0x8f187aa05619a017077f5308904739877ce9ea21"), (&[196], "0x57fb37d035e6ad0e687e0a50dc3f515691deb815"), (&[8453], "0xc3de830ea07524a0761646a6a4e4be0e114a3c83"),
    // arb
    (&[42161], "0x912ce59144191c1204e64559fe8253a0e49e6548"), (&[1], "0xb50721bcf8d664c30412cfbc6cf7a15145234ad1"),
    // op
    (&[10], "0x4200000000000000000000000000000000000042"),
    // jup
    (&[-1], "JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN"), (&[130], "0xbe51a5e8fa434f09663e8fb4cce79d0b2381afad"),
    // ray
    (&[-1], "4k3Dyjzvzp8eMZWUXbBCjEvwSkkk59S5iCNLY3QrkX6R"),
    // orca
    (&[-1], "orcaEKTdK7LKz57vaAYr9QeNsVEPfiu6QeMU1kektZE"),
    // aave
    (&[1], "0x7fc66500c84a76ad7e9c93437bfc5ac33e2ddae9"), (&[10], "0x76fb31fb4af56892a25e32cfc43de717950c9278"), (&[137], "0xd6df932a45c0f255f85145f286ea0b292b21c90b"), (&[42161], "0xba5ddd1f9d7f570dc94a51479a000e3bce967196"), (&[8453], "0x63706e401c06ac8513145b7687a14804d17f814b"), (&[43114], "0x63a72806098bd3d9520cc43356dd78afe5d386d9"), (&[-1], "AavE1kKKnesPw4MuRJmJ9jZs9QzEE8CPxQ3ViczUDfc1"), (&[56], "0xfb6115445bff7b52feb98650c87f44907e58f802"),
    // link
    (&[1], "0x514910771af9ca656af840dff83e8264ecf986ca"), (&[8453], "0x88fb150bdc53a65fe94dea0c9ba0a6daf8c6e196"), (&[196], "0x8af9711b44695a5a081f25ab9903ddb73acf8fa9"), (&[42161], "0xf97f4df75117a78c1a5a0dbb814af92458539fb4"), (&[10], "0x350a791bfc2c21f9ed5d10980dad2e2638ffa7f6"), (&[43114], "0x5947bb275c521040051d82396192181b413227a3"), (&[-1], "LinkhB3afbBKb2EQQu7s7umdZceV3wcvAUJhQAfQ23L"), (&[57073], "0x71052bae71c25c78e37fd12e5ff1101a71d9018f"), (&[4663], "0x492641f648a4986844848e0befe66d14817bce34"), (&[999], "0x1ac2ee68b8d038c982c1e1f73f596927dd70de59"), (&[56], "0xf8a0bf9cf54bb92f17374d9e9a321e6a111a51bd"), (&[5042], "0x76a443768a5e3b8d1aed0105fc250877841deb40"), (&[130], "0xef66491eab4bbb582c57b14778afd8dfb70d8a1a"), (&[143], "0x76f257b1dda5cc71bee4ef637fbdde4c801310a9"), (&[137], "0x53e0bca35ec356bd5dddfebbd1fc0fd03fabad39"),
    // zec
    (&[-1], "A7bdiYdS5GjqGFtxf17ppRHtDKPkkRqbKtR27dxvQXaS"),
    // crv
    (&[1], "0xd533a949740bb3306d119cc777fa900ba034cd52"), (&[42161], "0x11cdb42b0eb46d95f990bedd4695a6e3fa034978"), (&[10], "0x0994206dfe8de6ec6920ff4d779b0d950605fb53"), (&[8453], "0x8ee73c484a26e0a5df2ee2a4960b789967dd0415"), (&[137], "0x172370d5cd63279efa6d502dab29171933a610af"),
    // ldo
    (&[1], "0x5a98fcbea516cf06857215779fd812ca3bef1b32"), (&[10], "0xfdb794692724153d1488ccdbe0c56c252596735f"), (&[137], "0xc3c7d422809852031b44ab29eec9f1eff2a58756"), (&[42161], "0x13ad51ed4f1b7e9dc168d8a00cb3f4ddd85efa60"),
    // sky
    (&[1], "0x56072c95faa701256059aa122697b133aded9279"),
    // mkr
    (&[1], "0x9f8f72aa9304c8b593d555f12ef6589cc3a579a2"), (&[43114], "0x88128fd4b259552a9a1d457f435a6527aab72d42"), (&[137], "0x6f7c932e7684666c9fd1d44527765433e01ff61d"),
    // comp
    (&[1], "0xc00e94cb662c3520282e6f5717214004a7f26888"), (&[56], "0x52ce071bd9b1c4b00a0b92d298c512478cad67e8"), (&[8453], "0x9e1028f5f1d5ede59748ffcee5532509976840e0"), (&[42161], "0x354a6da3fcde098f8389cad84b0182725c6c91de"), (&[43114], "0xc3048e19e76cb9a3aa9d77d8c03c29fc906e2437"), (&[137], "0x8505b9d2254a7ae468c0e9dd10ccea3a837aef5c"),
    // pendle
    (&[1], "0x808507121b80c02388fad14726482e061b8da827"), (&[8453], "0xa99f6e6785da0f5d6fb42495fe424bce029eeb3e"), (&[56], "0xb3ed0a426155b79b898849803e3b36552f7ed507"), (&[999], "0xd6eb81136884713e843936843e286fd2a85a205a"), (&[143, 4663], "0x5e49e1f85813f2b65858860a3fa231b4186f2e0e"), (&[42161], "0x0c880f6761f1af8d9aa9c466984b80dab9a8c9e8"), (&[10], "0xbc7b1ff1c6989f006a1185318ed4e7b5796e66e1"),
    // ena
    (&[1], "0x57e114b691db790c35207b2e685d4a43181e6061"), (&[10, 8453, 42161, 43114], "0x58538e6a46e07434d7e7375bc268d3cb839c0133"), (&[-1], "72QvBVwpxqmheEPfaCwWSWqEFsUy3rhWt6JhQBMNTwD1"),
    // cake
    (&[56], "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82"), (&[1], "0x152649ea73beab28c5b49b26eb48f7ead6d4c898"), (&[8453], "0x3055913c90fcc1a6ce9a358911721eeb942013a1"), (&[-1], "4qQeZ5LwSz6HuupUu8jCtgXyW1mYQcNbFAW1sWZp89HL"), (&[42161], "0x1b896893dfc86bb67cf57767298b9073d2c1ba2c"),
    // okb
    (&[1], "0x75231f58b43240c9718dd58b4967c5114342a86c"),
    // wokb
    (&[196], "0xe538905cf8410324e03a5a23c1c177a474d59b2b"),
    // wmon
    (&[143], "0x3bd359c1119da7da1d913d1c4d2b7c461115433a"), (&[-1], "CrAr4RRJMBVwRsZtT62pEhfA9H5utymC2mVx8e7FreP2"),
    // jto
    (&[-1], "jtojtomepa8beP8AuQc6eXt5FriJwfFMwQx2v2f9mCL"),
    // pyth
    (&[-1], "HZ1JovNiVvGrGNiiYvEozEVgZ58xaU3RKwX8eACQBCt3"),
    // morpho
    (&[1], "0x58d97b57bb95320f9a05dc918aef65434969c2b2"), (&[8453], "0xbaa5cc21fd487b8fcc2f632f3f4e8d37262a0842"), (&[42161], "0x40bd670a58238e6e230c430bbb5ce6ec0d40df48"),
    // cbxrp
    (&[8453], "0xcb585250f852c6c6bf90434ab21a00f02833a4af"),
    // wxrp
    (&[1], "0x39fbbabf11738317a448031930706cd3e612e1b9"),
    // grt
    (&[1], "0xc944e90c64b2c07662a292be6244bdf05cda44a7"), (&[43114], "0x8a0cac13c7da965a312f08ea4229c37869e85cb9"), (&[42161], "0x9623063377ad1b27544c965ccd7342f7ea7e88c7"), (&[137], "0x5fe2b58c013d7601147dcdd68c143a77499f5531"),
    // gno
    (&[1], "0x6810e776880c02933d47db1b9fc05908e5386b96"), (&[42161], "0xa0b862f60edef4452f25b4160f177db44deb6cf1"),
    // ethfi
    (&[1], "0xfe0c30065b384f05761f15d0cc899d4f9f9cc0eb"), (&[42161], "0x7189fb5b6504bbff6a852b13b7b82a3c118fdc27"), (&[8453], "0x6c240dda6b5c336df09a4d011139beaaa1ea2aa2"),
    // eigen
    (&[1], "0xec53bf9167f50cdeb3ae105f56099aaab9061f83"), (&[8453], "0x2081ab0d9ec9e4303234ab26d86b20b3367946ee"),
    // ondo
    (&[1], "0xfaba6f8e4a5e8ab82f62fe7c39859fa577269be3"),
    // wxrp
    (&[1, 10, 999], "0xb73ee5488647a6302ebf5fee8af3152f6960ae4c"), (&[-1], "6UpQcMAb5xMzxc7ZfPaVMgx3KqsvKZdT5U718BzD5We2"),
    // cbzec
    (&[8453], "0xb2000000000000000000008501b13360000cb2ec"),
];

#[cfg(test)]
mod tests {
    use super::*;

    const ETH: &str = "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2";
    const WSTETH: &str = "0x7f39C581F595B53c5cb19bD0b3f8dA6c935E2Ca0";
    const USDC: &str = "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48";
    const DAI: &str = "0x6b175474e89094c44da98b954eedeac495271d0f";
    const FAKE: &str = "0x1111111111111111111111111111111111111111";

    fn pool(chain: &str, pair: &str, tokens: &[&str]) -> Pool {
        Pool { chain: chain.into(), pair: pair.into(), underlying_tokens: Some(tokens.iter().map(|t| t.to_string()).collect()), ..Pool::default() }
    }
    fn in_(c: Category, p: &Pool) -> bool {
        c.holds(p, 1_800_000_000)
    }

    #[test]
    fn a_copied_symbol_does_not_count() {
        let real = pool("Ethereum", "WETH-USDC", &[ETH, USDC]);
        assert!(in_(Category::BlueChip, &real) && !in_(Category::Correlated, &real) && known_coins(&real));
        let fake = pool("Ethereum", "WETH-USDC", &[FAKE, USDC]);
        assert!(!in_(Category::BlueChip, &fake) && !in_(Category::Correlated, &fake) && !known_coins(&fake));
        // The right address on another chain is another token.
        assert!(!in_(Category::BlueChip, &pool("Base", "WETH-USDC", &[ETH, USDC])));
        // Nothing to go by: no tokens, one token, a chain nobody knows.
        for p in [pool("Ethereum", "WETH-USDC", &[]), pool("Ethereum", "WETH-USDC", &[ETH]), pool("Nowhere", "WETH-USDC", &[ETH, USDC])] {
            assert!(!in_(Category::BlueChip, &p) && !in_(Category::Correlated, &p) && !known_coins(&p));
        }
    }

    #[test]
    fn same_price_is_by_what_a_coin_follows() {
        assert!(in_(Category::Correlated, &pool("Ethereum", "wstETH-WETH", &[WSTETH, ETH])));
        let dollars = pool("Ethereum", "DAI-USDC", &[DAI, USDC]);
        assert!(in_(Category::Correlated, &dollars) && in_(Category::Stablecoins, &dollars) && !in_(Category::BlueChip, &dollars));
        // A euro and a dollar are not the same price.
        assert!(!in_(Category::Correlated, &pool("Base", "EURC-USDC", &["0x60a3e35cc302bfa44cb288bc5a4f316fdb1adb42", "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913"])));
        // Solana's addresses keep their letters, Sui's come with and without leading zeros.
        let (sol, jito) = ("So11111111111111111111111111111111111111112", "J1toso1uCk3RLmjorhTtrVwY9HJ7X8V9yYac6Y7kGCPn");
        assert!(in_(Category::Correlated, &pool("Solana", "SOL-JitoSOL", &[sol, jito])) && !in_(Category::Correlated, &pool("Solana", "SOL-JitoSOL", &[sol, &jito.to_lowercase()])));
        assert!(in_(Category::Correlated, &pool("Sui", "haSUI-SUI", &["0xbde4ba4c2e274a60ce15c1cfff9e5c42e41654ac8b6d906a57efa4bd3c29f47d::hasui::HASUI", "0x2::sui::SUI"])));
    }

    #[test]
    fn new_needs_a_known_date() {
        let now = 1_800_000_000;
        let at = |t: Option<f64>| Category::New.holds(&Pool { created_at: t, ..Pool::default() }, now);
        let ago = |d: f64| Some(now as f64 - d * 86_400.0);
        assert!(at(ago(0.0)) && at(ago(29.9)) && !at(ago(30.1)) && !at(ago(-2.0)) && !at(None) && !at(Some(f64::NAN)));
    }

    #[test]
    fn names_and_words() {
        for n in NAMES {
            let c = Category::parse(n).ok().unwrap();
            assert_eq!((c.name(), &c.told()["definition"]), (n, &json!(c.definition())));
            assert!(!c.definition().contains(" - ") && c.definition().ends_with('.'));
        }
        assert_eq!(Category::parse(" Blue-Chip ").ok(), Some(Category::BlueChip));
        assert!(Category::parse("gems").is_err_and(|e| e.0.contains("blue_chip")) && Category::parse("").is_err());
    }

    #[test]
    fn every_address_is_written_right_and_once() {
        let mut seen = HashMap::new();
        for (f, _, at) in COINS {
            for (chains, a) in *at {
                for c in *chains {
                    let ok = match *c { SOLANA => (32..=44).contains(&a.len()) && !a.starts_with("0x"), SUI => a.contains("::"), _ => a.len() == 42 && a.starts_with("0x") && a[2..].chars().all(|x| x.is_ascii_hexdigit()) };
                    assert!(ok, "{c} {a}");
                    assert_eq!(seen.insert((*c, plain(*c, a)), *f), None, "twice: {c} {a}");
                }
            }
        }
        for (chains, a) in OTHERS {
            for c in *chains {
                assert!(seen.insert((*c, plain(*c, a)), Usd).is_none(), "twice: {c} {a}");
            }
        }
        assert!(known_coins(&pool("Ethereum", "UNI-WETH", &["0x1f9840a85d5aF5bf1D1762F925BDADdC4201F984", ETH])));
        // The wrapped gas coins the rest of the server uses are the ones written here.
        for c in [1, 8453, 10, 130, 42161, 56, 137, 43114] {
            assert!(coin(c, crate::tokens::wrapped_native(c).unwrap()).is_some(), "{c}");
        }
    }
}
