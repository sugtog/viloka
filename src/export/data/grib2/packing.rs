//! GRIB2 の整数表現を探す。復号後の binary32 が入力と一致した場合だけ採用する。

#[derive(Clone, Copy, Debug)]
pub(super) struct Simple {
    pub reference: f32,
    pub binary: i16,
    pub decimal: i16,
    pub bits: u8,
}
#[derive(Clone, Copy)]
pub(super) struct Encoder {
    reference: f64,
    decimal: f64,
    binary: f64,
    round: bool,
}
impl Encoder {
    pub fn get(self, value: f32) -> u32 {
        let x = f64::from(value) * self.decimal;
        let x = if self.round { x.round() } else { x };
        ((x - self.reference) * self.binary).round() as u32
    }
}
impl Simple {
    pub fn encoder(self) -> Encoder {
        Encoder {
            reference: f64::from(self.reference),
            decimal: 10_f64.powi(i32::from(self.decimal)),
            binary: 2_f64.powi(-i32::from(self.binary)),
            round: self.decimal != 0,
        }
    }
    fn matches_all(self, values: &[f32]) -> bool {
        let code = self.encoder();
        let reference = f64::from(self.reference);
        let binary = 2_f64.powi(i32::from(self.binary));
        let decimal = 10_f64.powi(-i32::from(self.decimal));
        // GDAL などは符号付き32ビット整数に展開し、倍率と加算も単精度で処理する。
        let b = binary as f32;
        let d = decimal as f32;
        if self.bits > 31 || !b.is_normal() || !(b * d).is_normal() {
            return false;
        }
        values.iter().copied().filter(|x| x.is_finite()).all(|x| {
            let n = code.get(x);
            let y = (reference + f64::from(n) * binary) * decimal;
            if n >= (1 << self.bits) || (y as f32).to_bits() != x.to_bits() {
                return false;
            }
            // 5.0 は和に十進倍率を掛ける。5.42 は基準値と倍率を先に換算する実装もある。
            let k = n as f32;
            let simple = (self.reference + k * b) * d;
            if simple.to_bits() != x.to_bits() {
                return false;
            }
            self.decimal == 0 || {
                let r = self.reference * d;
                let step = b * d;
                (r + k * step).to_bits() == x.to_bits()
                    && k.mul_add(step, r).to_bits() == x.to_bits()
            }
        })
    }
    #[cfg(test)]
    fn matches(self, x: f32) -> bool {
        self.matches_all(&[x])
    }
}

// f32 は f64 に正確に拡張できる。差の最下位 1 bit から二進尺度を求める。
fn binary_exponent(d: f64) -> i16 {
    let bits = d.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32 - 1023 - 52;
    let mantissa = (bits & ((1u64 << 52) - 1)) | (1u64 << 52);
    (exponent + mantissa.trailing_zeros() as i32) as i16
}
fn width(max: f64, reference: f32, exponent: i16) -> Option<u8> {
    let q = (max - f64::from(reference)) * 2_f64.powi(-i32::from(exponent));
    if !q.is_finite() || q < 0. || q > f64::from(i32::MAX) {
        return None;
    }
    let q = q.round() as u32;
    Some((u32::BITS - q.leading_zeros()) as u8)
}
fn binary(values: &[f32], reference: f32, max: f32) -> Option<Simple> {
    let mut e = i16::MAX;
    for x in values.iter().copied().filter(|x| x.is_finite()) {
        let d = f64::from(x) - f64::from(reference);
        if d > 0. {
            let next = binary_exponent(d);
            if next < e {
                e = next;
                width(f64::from(max), reference, e)?;
            }
        }
    }
    if e == i16::MAX {
        e = 0;
    }
    let p = Simple {
        reference,
        binary: e,
        decimal: 0,
        bits: width(f64::from(max), reference, e)?,
    };
    p.matches_all(values).then_some(p)
}

// 十進丸めが入力の f32 に正確に戻る場合だけ使用する。参照値自体も IEEE f32。
fn decimal(values: &[f32], min: f32, max: f32, d: i16, stride: usize) -> Option<Simple> {
    let factor = 10_f64.powi(i32::from(d));
    let inverse = 10_f64.powi(-i32::from(d));
    let lo = (f64::from(min) * factor).round();
    let hi = (f64::from(max) * factor).round();
    if !lo.is_finite() || !hi.is_finite() || lo.abs().max(hi.abs()) >= (1u64 << 52) as f64 {
        return None;
    }
    let mut r = lo as f32;
    if f64::from(r) > lo {
        r = r.next_down();
    }
    let base = f64::from(r);
    let mut union = 0u64;
    for x in values
        .iter()
        .step_by(stride)
        .copied()
        .filter(|x| x.is_finite())
        .chain([min, max])
    {
        let integer = (f64::from(x) * factor).round();
        if ((integer * inverse) as f32).to_bits() != x.to_bits() {
            return None;
        }
        let q = integer - base;
        if q < 0. || q > (1u64 << 52) as f64 || q.fract() != 0. {
            return None;
        }
        union |= q as u64;
    }
    let e = if union == 0 {
        0
    } else {
        union.trailing_zeros() as i16
    };
    let bits = width(hi, r, e)?;
    let p = Simple {
        reference: r,
        binary: e,
        decimal: d,
        bits,
    };
    if stride == 1 && !p.matches_all(values) {
        return None;
    }
    Some(p)
}

pub(super) fn choose(values: &[f32], min: f32, max: f32, count: usize) -> Option<Simple> {
    // 二進・十進パックは -0 の符号を保証できない。IEEE に戻す。
    if count < 4 || values.iter().any(|x| x.to_bits() == (-0.0_f32).to_bits()) {
        return None;
    }
    if min.to_bits() == max.to_bits() {
        return Some(Simple {
            reference: min,
            binary: 0,
            decimal: 0,
            bits: 0,
        });
    }
    let stride = (values.len() / 2048).max(1);
    let mut choices = Vec::new();
    if let Some(p) = binary(values, min, max) {
        choices.push(p);
    } else if min > 0.
        && let Some(p) = binary(values, 0., max)
    {
        // 正の場では、基準値を 0 に取ると復号時の桁落ちを避けられる場合がある。
        choices.push(p);
    }
    for d in 1..=9 {
        if let Some(p) = decimal(values, min, max, d, stride) {
            choices.push(p);
        }
    }
    choices.sort_by(|a, b| a.bits.cmp(&b.bits).then(a.decimal.cmp(&b.decimal)));
    for p in choices {
        let full = if p.decimal == 0 {
            Some(p)
        } else {
            decimal(values, min, max, p.decimal, 1)
        };
        if let Some(p) = full {
            return Some(p);
        }
    }
    None
}

pub(super) fn signed16(n: i16) -> [u8; 2] {
    (if n < 0 {
        n.unsigned_abs() | 0x8000
    } else {
        n as u16
    })
    .to_be_bytes()
}

// 走査順に整数を詰め、水平面と同じ大きさの追加配列を作らない。
pub(super) fn write(
    p: Simple,
    values: &[f32],
    out: &mut impl std::io::Write,
) -> std::io::Result<()> {
    if p.bits == 0 {
        return Ok(());
    }
    let code = p.encoder();
    let (mut buf, mut n) = (0u64, 0u8);
    let mut bytes = [0u8; 8192];
    let mut used = 0;
    for x in values.iter().copied().filter(|x| x.is_finite()) {
        buf = (buf << p.bits) | u64::from(code.get(x));
        n += p.bits;
        while n >= 8 {
            n -= 8;
            bytes[used] = (buf >> n) as u8;
            used += 1;
            if used == bytes.len() {
                out.write_all(&bytes)?;
                used = 0;
            }
        }
    }
    if n != 0 {
        bytes[used] = (buf << (8 - n)) as u8;
        used += 1;
    }
    out.write_all(&bytes[..used])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_codes_are_portable_to_signed_and_single_precision_decoders() {
        // 基準値0、刻み2^-27で16以上を表すと32ビット整数の最上位ビットが立つ。
        let q = [0., 2.0_f32.powi(-27), 1., 16.5];
        assert!(choose(&q, 0., 16.5, q.len()).is_none());

        // 25 bit の差分を f32 に丸めてから基準値を足すと 1 ULP ずれる海面水温。
        let sst = [7.46_f32, 25.789999, 25.949999, 31.26];
        let old = Simple {
            reference: sst[0],
            binary: -20,
            decimal: 0,
            bits: 25,
        };
        assert!(!old.matches_all(&sst));
        let p = choose(&sst, sst[0], sst[3], sst.len()).unwrap();
        assert!(p.bits <= 31);
        for x in sst {
            let code = p.encoder().get(x) as f32;
            let decoded = (p.reference + code * 2.0_f32.powi(p.binary.into()))
                * 10.0_f32.powi(-i32::from(p.decimal));
            assert_eq!(decoded.to_bits(), x.to_bits());
        }
    }

    #[test]
    fn decimal_scaling_must_round_trip_in_both_operation_orders() {
        // 単精度では (1 + 6) × 0.1 と 0.1 + 6 × 0.1 が異なる。
        let p = Simple {
            reference: 1.,
            binary: 0,
            decimal: 1,
            bits: 3,
        };
        assert!(!p.matches_all(&[0.1, 0.7]));
        assert!(p.matches_all(&[0.1, 0.2]));
    }

    #[test]
    fn exact_and_fallback() {
        for a in [
            (0..2048)
                .map(|i| (i as f32 - 1000.) * 0.125)
                .collect::<Vec<_>>(),
            (0..2048)
                .map(|i| ((i as f64 * 0.001) + 280.) as f32)
                .collect(),
        ] {
            let p = choose(&a, a[0], *a.last().unwrap(), a.len()).unwrap();
            assert!(a.iter().copied().all(|x| p.matches(x)));
        }
        assert!(choose(&[0., -0., 1., 2.], 0., 2., 4).is_none());
        let a = [1.0_f32, 1.0e-20, 1.0e20, 3.0];
        assert!(choose(&a, 1.0e-20, 1.0e20, a.len()).is_none());
    }
    #[test]
    fn packed_codes_fit_and_preserve_values() -> std::io::Result<()> {
        let mut seed = 17u32;
        for step in [0.125_f32, 0.001, 1.0e-6] {
            let values: Vec<_> = (0..4096)
                .map(|i| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    if i % 19 == 0 {
                        f32::NAN
                    } else {
                        ((seed % 50001) as f64 * f64::from(step) - 10.) as f32
                    }
                })
                .collect();
            let (n, lo, hi) = values.iter().copied().filter(|x| x.is_finite()).fold(
                (0usize, f32::INFINITY, f32::NEG_INFINITY),
                |(n, a, b), x| (n + 1, a.min(x), b.max(x)),
            );
            if let Some(p) = choose(&values, lo, hi, n) {
                assert!(p.matches_all(&values));
                let mut packed = Vec::new();
                write(p, &values, &mut packed)?;
                assert_eq!(packed.len(), (n * usize::from(p.bits)).div_ceil(8));
                for x in values.iter().copied().filter(|x| x.is_finite()) {
                    assert!(u64::from(p.encoder().get(x)) < (1u64 << p.bits));
                }
            }
        }
        Ok(())
    }
}
