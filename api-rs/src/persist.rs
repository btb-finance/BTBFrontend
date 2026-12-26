//! Small state kept across restarts as gzip JSON files in BTB_DATA_DIR (default: the system temp dir): the last pool
//! list, the open range-yield bands, the token logo cache. Losing them is never fatal, only slower to rebuild.

use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use serde::{de::DeserializeOwned, Serialize};
use std::io::Read;

pub fn data_dir() -> std::path::PathBuf {
    std::env::var("BTB_DATA_DIR").map(std::path::PathBuf::from).unwrap_or_else(|_| std::env::temp_dir())
}

fn path(name: &str) -> std::path::PathBuf {
    data_dir().join(format!("btb-{name}.json.gz"))
}

pub fn save<T: Serialize>(name: &str, v: &T) {
    // Serializing and gzipping a big list takes seconds of CPU: hand this worker's other tasks to the rest of the
    // runtime while it runs, so requests and the health check keep being answered.
    match tokio::runtime::Handle::try_current() {
        Ok(h) if h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => tokio::task::block_in_place(|| save_now(name, v)),
        _ => save_now(name, v),
    }
}

fn save_now<T: Serialize>(name: &str, v: &T) {
    let p = path(name);
    let tmp = p.with_extension("tmp");
    // Straight into the file: the text of the biggest lists is over 40 MB.
    let write = || -> std::io::Result<()> {
        let gz = GzEncoder::new(std::fs::File::create(&tmp)?, Compression::default());
        let mut w = std::io::BufWriter::with_capacity(64 << 10, gz);
        serde_json::to_writer(&mut w, v)?;
        w.into_inner().map_err(|e| e.into_error())?.finish()?;
        Ok(())
    };
    if write().is_ok() {
        let _ = std::fs::rename(tmp, p);
    }
}

pub fn load<T: DeserializeOwned>(name: &str) -> Option<T> {
    let bytes = std::fs::read(path(name)).ok()?;
    let mut s = Vec::new();
    GzDecoder::new(bytes.as_slice()).read_to_end(&mut s).ok()?;
    serde_json::from_slice(&s).ok()
}

/// The same for the biggest files, read piece by piece: slower, but their text (over 40 MB) is never in memory.
pub fn load_stream<T: DeserializeOwned>(name: &str) -> Option<T> {
    let f = std::fs::File::open(path(name)).ok()?;
    serde_json::from_reader(std::io::BufReader::with_capacity(64 << 10, GzDecoder::new(std::io::BufReader::new(f)))).ok()
}
