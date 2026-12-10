//! Durable file primitives used by the blob store and native save/export publication. The platform primitives live in
//! the leaf crate `designllm-fsx`, which the crates that cannot depend on core use as well.
use std::fs::File;
use std::io;
use sha2::{Digest, Sha256};

pub use designllm_fsx::{read_range, rename_durable, sync_file};

pub(crate) fn hash_file(file: File) -> io::Result<String> {
    let mut hasher = Sha256::new();
    io::copy(&mut io::BufReader::with_capacity(64 * 1024, file), &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}
