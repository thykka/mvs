//! Stable hashing for determinism checks (guardrail #5).
//!
//! Uses FNV-1a 64, which is stable across processes, platforms and Rust
//! versions, unlike `std`'s `DefaultHasher`.

const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Clone, Copy, Debug)]
pub struct StableHasher(u64);

impl Default for StableHasher {
    fn default() -> Self {
        Self(OFFSET)
    }
}

impl StableHasher {
    pub fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(PRIME);
        }
    }

    pub fn finish(self) -> u64 {
        self.0
    }
}

pub fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = StableHasher::default();
    h.write(bytes);
    h.finish()
}

/// Renders `frames` frames using a fresh renderer built by `make`, and returns
/// one hash per frame. Determinism tests call this twice and compare the results.
pub fn frame_hashes<R, M, F>(make: M, frames: u32, mut render: F) -> Vec<u64>
where
    M: FnOnce() -> R,
    F: FnMut(&mut R, u32) -> Vec<u8>,
{
    let mut renderer = make();
    (0..frames)
        .map(|i| hash_bytes(&render(&mut renderer, i)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a_known_vectors() {
        assert_eq!(hash_bytes(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(hash_bytes(b"a"), 0xaf63_dc4c_8601_ec8c);
    }
}
