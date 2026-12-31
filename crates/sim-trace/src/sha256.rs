use std::fmt::Write;

fn round_constants() -> [u32; 64] {
    // FIPS 180-4, 4.2.2: the first 32 fraction bits of the cube roots of the first 64 primes.
    let mut out = [0; 64];
    let primes = (2u128..).filter(|n| (2..*n).take_while(|d| d * d <= *n).all(|d| n % d != 0));
    for (k, p) in out.iter_mut().zip(primes) {
        *k = root_fraction(p, 3);
    }
    out
}

/// The low 32 bits of `floor(p^(1/n) * 2^32)`, found by bisection.
fn root_fraction(p: u128, n: u32) -> u32 {
    let target = p << (32 * n);
    let (mut low, mut high) = (0u128, 1u128 << 37);
    while high - low > 1 {
        let mid = (low + high) / 2;
        if mid.pow(n) <= target {
            low = mid;
        } else {
            high = mid;
        }
    }
    low as u32
}

/// SHA-256 of `data`.
///
/// Purpose: Identify firmware and scenario files in evidence without another dependency.
/// Reference: Req: FILE-005, plans/20261230_215228_e200-sim-parallel-build.md
/// Reference: FIPS 180-4, 5.1.1, 5.3.3 and 6.2.2
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let k = round_constants();
    let mut h = [2u128, 3, 5, 7, 11, 13, 17, 19].map(|p| root_fraction(p, 2));
    let mut tail = data.as_chunks::<64>().1.to_vec();
    tail.push(0x80);
    while tail.len() % 64 != 56 {
        tail.push(0);
    }
    tail.extend((data.len() as u64).wrapping_mul(8).to_be_bytes());
    for block in data.as_chunks::<64>().0.iter().chain(tail.as_chunks().0) {
        let mut w = [0u32; 64];
        for (word, bytes) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *word = bytes.iter().fold(0, |a, b| a << 8 | u32::from(*b));
        }
        for t in 16..64 {
            let (a, b) = (w[t - 15], w[t - 2]);
            let s0 = a.rotate_right(7) ^ a.rotate_right(18) ^ (a >> 3);
            let s1 = b.rotate_right(17) ^ b.rotate_right(19) ^ (b >> 10);
            w[t] = s1
                .wrapping_add(w[t - 7])
                .wrapping_add(s0)
                .wrapping_add(w[t - 16]);
        }
        let mut v = h;
        for (kt, wt) in k.iter().zip(w) {
            let [a, b, c, d, e, f, g, last] = v;
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let t1 = last
                .wrapping_add(s1)
                .wrapping_add((e & f) ^ (!e & g))
                .wrapping_add(*kt)
                .wrapping_add(wt);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let t2 = s0.wrapping_add((a & b) ^ (a & c) ^ (b & c));
            v = [t1.wrapping_add(t2), a, b, c, d.wrapping_add(t1), e, f, g];
        }
        for (x, y) in h.iter_mut().zip(v) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0; 32];
    for (bytes, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        *bytes = word.to_be_bytes();
    }
    out
}

/// Lower-case hexadecimal digits.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_vectors() {
        // FIPS 180-2 appendix B.1 to B.3, and the empty message of the NIST CAVP set.
        for (data, want) in [
            (
                &b"abc"[..],
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
            (
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
            ),
            (
                &[b'a'; 1_000_000],
                "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0",
            ),
            (
                b"",
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            ),
        ] {
            assert_eq!(hex(&sha256(data)), want);
        }
    }
}
