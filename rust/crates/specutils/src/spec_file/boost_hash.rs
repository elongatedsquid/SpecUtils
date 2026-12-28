// Ported from: 3rdparty/code_from_boost/hash/hash.hpp

//! Exact port of the extracted Boost 1.85 `boost::hash` / `hash_combine`
//! used by [`SpecFile::generate_psuedo_uuid`](super::SpecFile::generate_psuedo_uuid).

#[cfg(target_pointer_width = "64")]
#[inline]
fn hash_mix(mut x: usize) -> usize {
    let mut v = x as u64;
    const M: u64 = (0x0e98_46af_u64 << 32) + 0x9b1a_615d_u64;
    v ^= v >> 32;
    v = v.wrapping_mul(M);
    v ^= v >> 32;
    v = v.wrapping_mul(M);
    v ^= v >> 28;
    x = v as usize;
    x
}

#[cfg(target_pointer_width = "32")]
#[inline]
fn hash_mix(x: usize) -> usize {
    let mut v = x as u32;
    const M1: u32 = 0x21f0_aaad;
    const M2: u32 = 0x735a_2d97;
    v ^= v >> 16;
    v = v.wrapping_mul(M1);
    v ^= v >> 15;
    v = v.wrapping_mul(M2);
    v ^= v >> 15;
    v as usize
}

#[cfg(target_pointer_width = "64")]
#[inline]
fn mulx(x: u64, y: u64) -> u64 {
    let r = u128::from(x) * u128::from(y);
    (r as u64) ^ ((r >> 64) as u64)
}

#[inline]
fn read32le(p: &[u8]) -> u32 {
    u32::from(p[0]) | (u32::from(p[1]) << 8) | (u32::from(p[2]) << 16) | (u32::from(p[3]) << 24)
}

#[cfg(target_pointer_width = "64")]
#[inline]
fn read64le(p: &[u8]) -> u64 {
    u64::from(p[0])
        | (u64::from(p[1]) << 8)
        | (u64::from(p[2]) << 16)
        | (u64::from(p[3]) << 24)
        | (u64::from(p[4]) << 32)
        | (u64::from(p[5]) << 40)
        | (u64::from(p[6]) << 48)
        | (u64::from(p[7]) << 56)
}

#[cfg(target_pointer_width = "64")]
fn hash_range_bytes(seed: usize, bytes: &[u8]) -> usize {
    let mut p = bytes;
    let mut n = bytes.len();

    const Q: u64 = 0x9e37_79b9_7f4a_7c15;
    const K: u64 = 0xdf44_2d22_ce48_59b9;

    let mut w = mulx((seed as u64).wrapping_add(Q), K);
    let mut h = w ^ (n as u64);

    while n >= 8 {
        let v1 = read64le(p);
        w = w.wrapping_add(Q);
        h ^= mulx(v1.wrapping_add(w), K);
        p = &p[8..];
        n -= 8;
    }

    let v1: u64 = if n >= 4 {
        (u64::from(read32le(&p[(n - 4)..])) << ((n - 4) * 8)) | u64::from(read32le(p))
    } else if n >= 1 {
        let x1 = (n - 1) & 2;
        let x2 = n >> 1;
        (u64::from(p[x1]) << (x1 * 8)) | (u64::from(p[x2]) << (x2 * 8)) | u64::from(p[0])
    } else {
        0
    };

    w = w.wrapping_add(Q);
    h ^= mulx(v1.wrapping_add(w), K);

    mulx(h.wrapping_add(w), K) as usize
}

#[cfg(target_pointer_width = "32")]
fn hash_range_bytes(seed: usize, bytes: &[u8]) -> usize {
    let mut p = bytes;
    let mut n = bytes.len();

    const Q: u32 = 0x9e37_79b9;
    const K: u32 = 0xe35e_67b1;

    let mut h = u64::from((seed as u32).wrapping_add(Q)) * u64::from(K);
    let mut w = (h & 0xFFFF_FFFF) as u32;
    h ^= n as u64;

    while n >= 4 {
        let v1 = read32le(p);
        w = w.wrapping_add(Q);
        h ^= u64::from(v1.wrapping_add(w)) * u64::from(K);
        p = &p[4..];
        n -= 4;
    }

    let v1: u32 = if n >= 1 {
        let x1 = (n - 1) & 2;
        let x2 = n >> 1;
        (u32::from(p[x1]) << (x1 * 8)) | (u32::from(p[x2]) << (x2 * 8)) | u32::from(p[0])
    } else {
        0
    };

    w = w.wrapping_add(Q);
    h ^= u64::from(v1.wrapping_add(w)) * u64::from(K);

    w = w.wrapping_add(Q);
    let lo = (h & 0xFFFF_FFFF) as u32;
    let hi = (h >> 32) as u32;
    h ^= u64::from(lo.wrapping_add(w)) * u64::from(hi.wrapping_add(w).wrapping_add(K));

    (((h & 0xFFFF_FFFF) as u32) ^ ((h >> 32) as u32)) as usize
}

/// Trait matching `boost_hash::hash_value`.
pub trait BoostHash {
    fn boost_hash_value(&self) -> usize;
}

impl BoostHash for f32 {
    #[inline]
    fn boost_hash_value(&self) -> usize {
        let v = *self + 0.0_f32; // normalize -0.0 to +0.0
        v.to_bits() as usize
    }
}

impl BoostHash for f64 {
    #[inline]
    fn boost_hash_value(&self) -> usize {
        let v = *self + 0.0_f64;
        let w = v.to_bits();
        #[cfg(target_pointer_width = "64")]
        {
            w as usize
        }
        #[cfg(target_pointer_width = "32")]
        {
            let mut seed: usize = 0;
            seed = ((w >> 32) as usize).wrapping_add(hash_mix(seed));
            seed = (w as usize).wrapping_add(hash_mix(seed));
            seed
        }
    }
}

impl BoostHash for i32 {
    #[inline]
    fn boost_hash_value(&self) -> usize {
        *self as isize as usize
    }
}

impl BoostHash for usize {
    #[inline]
    fn boost_hash_value(&self) -> usize {
        *self
    }
}

impl BoostHash for str {
    #[inline]
    fn boost_hash_value(&self) -> usize {
        hash_range_bytes(0, self.as_bytes())
    }
}

impl BoostHash for String {
    #[inline]
    fn boost_hash_value(&self) -> usize {
        hash_range_bytes(0, self.as_bytes())
    }
}

impl<T: BoostHash> BoostHash for [T] {
    #[inline]
    fn boost_hash_value(&self) -> usize {
        let mut seed = 0usize;
        for val in self {
            hash_combine(&mut seed, val);
        }
        seed
    }
}

impl<T: BoostHash> BoostHash for Vec<T> {
    #[inline]
    fn boost_hash_value(&self) -> usize {
        self.as_slice().boost_hash_value()
    }
}

/// Exact equivalent of `boost_hash::hash_combine(seed, v)`.
#[inline]
pub fn hash_combine<T: BoostHash + ?Sized>(seed: &mut usize, v: &T) {
    *seed = hash_mix(
        seed.wrapping_add(0x9e37_79b9)
            .wrapping_add(v.boost_hash_value()),
    );
}
