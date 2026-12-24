//! Pure-Rust NIST P-256 (`secp256r1`) field, scalar, and Jacobian point arithmetic
//! for RFC 9383 `SPAKE2+-P256-SHA256-HKDF-SHA256-HMAC-SHA256`.
//!
//! Uses 256-bit unsigned limbs (`[u64; 4]`, little-endian) with wide 512-bit
//! multiplication and exact modular reduction for prime `p` and group order `n`.
use std::cmp::Ordering;

pub type U256 = [u64; 4];

/// P-256 base field prime `p = 2^256 - 2^224 + 2^192 + 2^96 - 1`.
pub const P: U256 = [
    0xffff_ffff_ffff_ffff,
    0x0000_0000_ffff_ffff,
    0x0000_0000_0000_0000,
    0xffff_ffff_0000_0001,
];

/// P-256 group order `n`.
pub const N: U256 = [
    0xf3b9_cac2_fc63_2551,
    0xbce6_faad_a717_9e84,
    0xffff_ffff_ffff_ffff,
    0xffff_ffff_0000_0000,
];

/// Curve parameter `b`.
pub const B: U256 = [
    0x3bce_3c3e_27d2_604b,
    0x651d_06b0_cc53_b0f6,
    0xb3eb_bd55_7698_86bc,
    0x5ac6_35d8_aa3a_93e7,
];

/// Standard base point `G` X coordinate.
pub const GX: U256 = [
    0xf4a1_3945_d898_c296,
    0x7703_7d81_2deb_33a0,
    0xf8bc_e6e5_63a4_40f2,
    0x6b17_d1f2_e12c_4247,
];

pub const ZERO: U256 = [0, 0, 0, 0];
pub const ONE: U256 = [1, 0, 0, 0];

/// True generator Y coordinate: `4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5`.
pub const fn g_point() -> Point {
    Point {
        x: GX,
        y: [
            0xcbb6_4068_37bf_51f5,
            0x2bce_3357_6b31_5ece,
            0x8ee7_eb4a_7c0f_9e16,
            0x4fe3_42e2_fe1a_7f9b,
        ],
        z: ONE,
    }
}

/// Jacobian projective point `(X, Y, Z)` representing affine `(X/Z^2, Y/Z^3)`.
/// `Z == 0` encodes the point at infinity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Point {
    pub x: U256,
    pub y: U256,
    pub z: U256,
}

pub const INFINITY: Point = Point {
    x: ZERO,
    y: ONE,
    z: ZERO,
};

pub fn from_be_32(b: &[u8; 32]) -> U256 {
    [
        u64::from_be_bytes(b[24..32].try_into().unwrap()),
        u64::from_be_bytes(b[16..24].try_into().unwrap()),
        u64::from_be_bytes(b[8..16].try_into().unwrap()),
        u64::from_be_bytes(b[0..8].try_into().unwrap()),
    ]
}

pub fn to_be_32(a: &U256) -> [u8; 32] {
    let mut out = [0u8; 32];
    out[0..8].copy_from_slice(&a[3].to_be_bytes());
    out[8..16].copy_from_slice(&a[2].to_be_bytes());
    out[16..24].copy_from_slice(&a[1].to_be_bytes());
    out[24..32].copy_from_slice(&a[0].to_be_bytes());
    out
}

pub fn cmp_u256(a: &U256, b: &U256) -> Ordering {
    for i in (0..4).rev() {
        match a[i].cmp(&b[i]) {
            Ordering::Equal => continue,
            other => return other,
        }
    }
    Ordering::Equal
}

pub fn is_zero(a: &U256) -> bool {
    (a[0] | a[1] | a[2] | a[3]) == 0
}

fn add_raw(a: &U256, b: &U256) -> (U256, u64) {
    let mut out = [0u64; 4];
    let mut carry = 0u128;
    for i in 0..4 {
        let sum = a[i] as u128 + b[i] as u128 + carry;
        out[i] = sum as u64;
        carry = sum >> 64;
    }
    (out, carry as u64)
}

fn sub_raw(a: &U256, b: &U256) -> (U256, u64) {
    let mut out = [0u64; 4];
    let mut borrow = 0u128;
    for i in 0..4 {
        let diff = (a[i] as u128).wrapping_sub(b[i] as u128).wrapping_sub(borrow);
        out[i] = diff as u64;
        borrow = (diff >> 127) & 1;
    }
    (out, borrow as u64)
}

pub fn add_mod(a: &U256, b: &U256, m: &U256) -> U256 {
    let (s, c) = add_raw(a, b);
    if c != 0 || cmp_u256(&s, m) != Ordering::Less {
        sub_raw(&s, m).0
    } else {
        s
    }
}

pub fn sub_mod(a: &U256, b: &U256, m: &U256) -> U256 {
    let (d, borrow) = sub_raw(a, b);
    if borrow != 0 {
        add_raw(&d, m).0
    } else {
        d
    }
}

/// Reduce a 512-bit integer (little-endian `[u64; 8]`) modulo `m` using binary long reduction.
/// Simple, exact, and branch-minimal for `p` and `n`.
pub fn reduce_bytes_mod(be_bytes: &[u8], m: &U256) -> U256 {
    let mut acc = ZERO;
    for &byte in be_bytes {
        for bit in (0..8).rev() {
            acc = add_mod(&acc, &acc, m);
            if ((byte >> bit) & 1) != 0 {
                acc = add_mod(&acc, &ONE, m);
            }
        }
    }
    acc
}

pub fn mul_mod(a: &U256, b: &U256, m: &U256) -> U256 {
    let mut wide = [0u64; 8];
    for i in 0..4 {
        let mut carry = 0u128;
        for j in 0..4 {
            let prod = a[i] as u128 * b[j] as u128 + wide[i + j] as u128 + carry;
            wide[i + j] = prod as u64;
            carry = prod >> 64;
        }
        wide[i + 4] = carry as u64;
    }
    let mut acc = ZERO;
    for limb in (0..8).rev() {
        let w = wide[limb];
        for bit in (0..64).rev() {
            acc = add_mod(&acc, &acc, m);
            if ((w >> bit) & 1) != 0 {
                acc = add_mod(&acc, &ONE, m);
            }
        }
    }
    acc
}

pub fn sqr_mod(a: &U256, m: &U256) -> U256 {
    mul_mod(a, a, m)
}

pub fn pow_mod(base: &U256, exp: &U256, m: &U256) -> U256 {
    let mut res = ONE;
    let mut b = *base;
    for &word in exp {
        for bit in 0..64 {
            if ((word >> bit) & 1) != 0 {
                res = mul_mod(&res, &b, m);
            }
            b = sqr_mod(&b, m);
        }
    }
    res
}

pub fn inv_mod_p(a: &U256) -> U256 {
    // p - 2
    let exp = sub_raw(&P, &[2, 0, 0, 0]).0;
    pow_mod(a, &exp, &P)
}

/// Square root mod `p` (`p ≡ 3 (mod 4)` -> `a^((p+1)/4) mod p`).
pub fn sqrt_mod_p(a: &U256) -> Option<U256> {
    // (p + 1) / 4 = 0x3fffffff_c0000000_40000000_00000000_00000000_40000000_00000000_00000000
    let exp: U256 = [
        0x0000_0000_0000_0000,
        0x0000_0000_4000_0000,
        0x4000_0000_0000_0000,
        0x3fff_ffff_c000_0000,
    ];
    let root = pow_mod(a, &exp, &P);
    (sqr_mod(&root, &P) == *a).then_some(root)
}

pub fn point_double(pt: &Point) -> Point {
    if is_zero(&pt.z) || is_zero(&pt.y) {
        return INFINITY;
    }
    // P-256 has a = -3, so M = 3 * (X - Z^2) * (X + Z^2).
    let z2 = sqr_mod(&pt.z, &P);
    let t1 = sub_mod(&pt.x, &z2, &P);
    let t2 = add_mod(&pt.x, &z2, &P);
    let prod = mul_mod(&t1, &t2, &P);
    let m = add_mod(&add_mod(&prod, &prod, &P), &prod, &P);

    let y2 = sqr_mod(&pt.y, &P);
    let xy2 = mul_mod(&pt.x, &y2, &P);
    let s = add_mod(&add_mod(&xy2, &xy2, &P), &add_mod(&xy2, &xy2, &P), &P);
    let m2 = sqr_mod(&m, &P);
    let x3 = sub_mod(&m2, &add_mod(&s, &s, &P), &P);

    let y4 = sqr_mod(&y2, &P);
    let y4_2 = add_mod(&y4, &y4, &P);
    let y4_4 = add_mod(&y4_2, &y4_2, &P);
    let y4_8 = add_mod(&y4_4, &y4_4, &P);
    let y3 = sub_mod(&mul_mod(&m, &sub_mod(&s, &x3, &P), &P), &y4_8, &P);

    let yz = mul_mod(&pt.y, &pt.z, &P);
    let z3 = add_mod(&yz, &yz, &P);
    Point { x: x3, y: y3, z: z3 }
}

pub fn point_add(p1: &Point, p2: &Point) -> Point {
    if is_zero(&p1.z) {
        return *p2;
    }
    if is_zero(&p2.z) {
        return *p1;
    }
    let z1z1 = sqr_mod(&p1.z, &P);
    let z2z2 = sqr_mod(&p2.z, &P);
    let u1 = mul_mod(&p1.x, &z2z2, &P);
    let u2 = mul_mod(&p2.x, &z1z1, &P);
    let s1 = mul_mod(&p1.y, &mul_mod(&p2.z, &z2z2, &P), &P);
    let s2 = mul_mod(&p2.y, &mul_mod(&p1.z, &z1z1, &P), &P);
    if u1 == u2 {
        return if s1 == s2 { point_double(p1) } else { INFINITY };
    }
    let h = sub_mod(&u2, &u1, &P);
    let h2 = sqr_mod(&h, &P);
    let h3 = mul_mod(&h, &h2, &P);
    let r = sub_mod(&s2, &s1, &P);
    let v = mul_mod(&u1, &h2, &P);
    let x3 = sub_mod(&sub_mod(&sqr_mod(&r, &P), &h3, &P), &add_mod(&v, &v, &P), &P);
    let y3 = sub_mod(&mul_mod(&r, &sub_mod(&v, &x3, &P), &P), &mul_mod(&s1, &h3, &P), &P);
    let z3 = mul_mod(&mul_mod(&p1.z, &p2.z, &P), &h, &P);
    Point { x: x3, y: y3, z: z3 }
}

pub fn point_neg(p: &Point) -> Point {
    if is_zero(&p.z) {
        return INFINITY;
    }
    Point {
        x: p.x,
        y: sub_mod(&ZERO, &p.y, &P),
        z: p.z,
    }
}

pub fn point_mul(k: &U256, pt: &Point) -> Point {
    let mut r0 = INFINITY;
    let mut r1 = *pt;
    for limb in (0..4).rev() {
        for bit in (0..64).rev() {
            if ((k[limb] >> bit) & 1) == 0 {
                r1 = point_add(&r0, &r1);
                r0 = point_double(&r0);
            } else {
                r0 = point_add(&r0, &r1);
                r1 = point_double(&r1);
            }
        }
    }
    r0
}

pub fn to_affine(pt: &Point) -> Option<(U256, U256)> {
    if is_zero(&pt.z) {
        return None;
    }
    let z_inv = inv_mod_p(&pt.z);
    let z_inv2 = sqr_mod(&z_inv, &P);
    let z_inv3 = mul_mod(&z_inv2, &z_inv, &P);
    Some((mul_mod(&pt.x, &z_inv2, &P), mul_mod(&pt.y, &z_inv3, &P)))
}

pub fn on_curve(x: &U256, y: &U256) -> bool {
    if cmp_u256(x, &P) != Ordering::Less || cmp_u256(y, &P) != Ordering::Less {
        return false;
    }
    let lhs = sqr_mod(y, &P);
    let x2 = sqr_mod(x, &P);
    let x3 = mul_mod(&x2, x, &P);
    let three_x = add_mod(&add_mod(x, x, &P), x, &P);
    let rhs = add_mod(&sub_mod(&x3, &three_x, &P), &B, &P);
    lhs == rhs
}

pub fn encode_uncompressed(pt: &Point) -> Option<[u8; 65]> {
    let (x, y) = to_affine(pt)?;
    let mut out = [0u8; 65];
    out[0] = 0x04;
    out[1..33].copy_from_slice(&to_be_32(&x));
    out[33..65].copy_from_slice(&to_be_32(&y));
    Some(out)
}

pub fn encode_compressed(pt: &Point) -> Option<[u8; 33]> {
    let (x, y) = to_affine(pt)?;
    let mut out = [0u8; 33];
    out[0] = if (y[0] & 1) == 0 { 0x02 } else { 0x03 };
    out[1..33].copy_from_slice(&to_be_32(&x));
    Some(out)
}

pub fn decode_sec1(bytes: &[u8]) -> Option<Point> {
    match bytes.len() {
        65 if bytes[0] == 0x04 => {
            let x = from_be_32(bytes[1..33].try_into().ok()?);
            let y = from_be_32(bytes[33..65].try_into().ok()?);
            on_curve(&x, &y).then_some(Point { x, y, z: ONE })
        }
        33 if bytes[0] == 0x02 || bytes[0] == 0x03 => {
            let x = from_be_32(bytes[1..33].try_into().ok()?);
            if cmp_u256(&x, &P) != Ordering::Less {
                return None;
            }
            let x3 = mul_mod(&sqr_mod(&x, &P), &x, &P);
            let three_x = add_mod(&add_mod(&x, &x, &P), &x, &P);
            let rhs = add_mod(&sub_mod(&x3, &three_x, &P), &B, &P);
            let mut y = sqrt_mod_p(&rhs)?;
            let want_odd = bytes[0] == 0x03;
            if ((y[0] & 1) == 1) != want_odd {
                y = sub_mod(&ZERO, &y, &P);
            }
            on_curve(&x, &y).then_some(Point { x, y, z: ONE })
        }
        _ => None,
    }
}
