//! Hashing for compiler/runtime-generated integer identifiers.
use std::hash::Hasher;

// Keys are internal, sequential arena indices, never user-controlled hash keys.
// A word mixer avoids SipHash on every edge of a transferred graph.
#[derive(Default)]
pub(super) struct IndexHasher(u64);
impl Hasher for IndexHasher {
    fn write(&mut self, _: &[u8]) {
        unreachable!("index maps only hash compiler/runtime IDs")
    }
    fn write_usize(&mut self, value: usize) {
        self.0 = (value as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

/// A hasher for keys made of several runtime IDs, such as a call key.
///
/// It mixes each word into the state with a rotate, an xor and a multiply.
/// The keys are arena indices that the session allocates, so the hasher does
/// not need SipHash's resistance to chosen keys.
#[derive(Default)]
pub(super) struct WordHasher(u64);
impl WordHasher {
    #[inline]
    fn add(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}
impl Hasher for WordHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.add(u64::from_le_bytes(word));
        }
    }
    #[inline]
    fn write_u8(&mut self, value: u8) {
        self.add(value as u64);
    }
    #[inline]
    fn write_u64(&mut self, value: u64) {
        self.add(value);
    }
    #[inline]
    fn write_usize(&mut self, value: usize) {
        self.add(value as u64);
    }
    #[inline]
    fn finish(&self) -> u64 {
        // The multiply leaves the low bits weakest, and the table reads them.
        self.0 ^ (self.0 >> 32)
    }
}
