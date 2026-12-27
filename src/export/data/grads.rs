//! GrADS の平面を X, Y, Z, VAR, T の順に格納する。制御ファイルとバイナリを対で保存する。
use super::Grid;
use crate::time::{Calendar, Stamp};
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashSet, fmt::Write as _, fs::File, io::Write as _, os::unix::fs::FileExt,
    path::Path,
};
use tempfile::NamedTempFile;

pub(crate) const MESSAGES: &[(&str, &str)] = &[
    (
        "GrADS のデータ名に空白や制御文字を使えません",
        "The GrADS data filename cannot contain whitespace or control characters",
    ),
    (
        "GrADS の格子座標を確認してください",
        "Check the GrADS grid coordinates",
    ),
    (
        "GrADS の座標境界の形状が不正です",
        "Invalid GrADS coordinate bounds",
    ),
    (
        "GrADS で表せない暦または時刻間隔です",
        "The calendar or time interval cannot be represented by GrADS",
    ),
    (
        "GrADS の変数名を確認してください",
        "Check the GrADS variable names",
    ),
    (
        "GrADS のデータサイズが大きすぎます",
        "The GrADS dataset is too large",
    ),
    (
        "GrADS の格子面の形状が一致しません",
        "The GrADS plane shape does not match",
    ),
    (
        "GrADS の格子面が重複しています",
        "A GrADS plane was written more than once",
    ),
    (
        "GrADS の格子面が不足しています",
        "Some GrADS planes were not written",
    ),
    (
        "GrADS の欠測値に使える値がありません",
        "No collision-free GrADS missing value is available",
    ),
];

const SLOTS: usize = 254 * 16;
// UNDEF の周囲 ±1e-5 倍の値も GrADS は欠測とみなす。
// 互いに離れた正規 f32 候補から、実値と重ならない値を選ぶ。
struct Missing {
    blocked: [bool; SLOTS * 2],
    present: bool,
}

impl Missing {
    fn new() -> Self {
        Self {
            blocked: [false; SLOTS * 2],
            present: false,
        }
    }
    fn candidate(i: usize) -> f32 {
        let sign = if i < SLOTS { 0 } else { 1 << 31 };
        let rank = i % SLOTS;
        f32::from_bits(sign | (((rank + 16) as u32) << 19))
    }
    fn observe(&mut self, x: f32) {
        if !x.is_finite() {
            self.present = true;
            return;
        }
        let bits = x.to_bits() & 0x7fff_ffff;
        let sign = usize::from(x.is_sign_negative()) * SLOTS;
        let high = (bits >> 19) as i32 - 16;
        for rank in [high, high + 1] {
            if (0..SLOTS as i32).contains(&rank) {
                let i = sign + rank as usize;
                let v = f64::from(Self::candidate(i));
                if (f64::from(x) - v).abs() <= v.abs() / 1e5 {
                    self.blocked[i] = true;
                }
            }
        }
    }
    fn value(&self) -> Result<f32> {
        // 通常の物理量から離れた -2^100 を優先する。
        let preferred = SLOTS + (100 + 126) * 16;
        std::iter::once(preferred)
            .chain(
                (-100_i32..100)
                    .rev()
                    .map(|e| SLOTS + (e + 126) as usize * 16),
            )
            .chain(0..self.blocked.len())
            .find(|&i| !self.blocked[i])
            .map(Self::candidate)
            .context("GrADS の欠測値に使える値がありません")
    }
}

fn clean(s: &str, max: usize) -> String {
    // 制御ファイルの行長を守り、属性値から新しい命令を作らせない。
    let s = s
        .split_whitespace()
        .map(|v| v.chars().filter(|c| !c.is_control()).collect::<String>())
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

fn axis(out: &mut String, name: &str, values: &[f64]) -> Result<()> {
    ensure!(
        !values.is_empty() && values.iter().all(|x| x.is_finite()),
        "GrADS の格子座標を確認してください"
    );
    if values.len() == 1 {
        writeln!(out, "{name} 1 LINEAR {:e} 1", values[0])?;
    } else {
        writeln!(out, "{name} {} LEVELS", values.len())?;
        // GrADS の各行は255文字以内。
        for chunk in values.chunks(4) {
            for value in chunk {
                write!(out, " {value:e}")?;
            }
            out.push('\n');
        }
    }
    Ok(())
}

fn clock(grid: &Grid) -> Result<String> {
    const MONTHS: [&str; 12] = [
        "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
    ];
    let times = &grid.times;
    if times.is_empty() {
        return Ok("TDEF 1 LINEAR 00Z01JAN2000 1DY\n".into());
    }
    let cal = grid.calendar;
    ensure!(
        matches!(cal, Calendar::Gregorian | Calendar::NoLeap),
        "GrADS で表せない暦または時刻間隔です"
    );
    for &t in times {
        ensure!(
            t.year > 0
                && t.year <= 9999
                && t.second == 0
                && Stamp::new(t.year, t.month, t.day, t.hour, t.minute, t.second, cal).is_ok(),
            "GrADS で表せない暦または時刻間隔です"
        );
    }
    let t = times[0];
    let step = if times.len() == 1 {
        "1DY".to_owned()
    } else {
        let delta = times[1].seconds(cal) - t.seconds(cal);
        let regular = delta > 0
            && delta % 60 == 0
            && times
                .windows(2)
                .all(|p| p[1].seconds(cal) - p[0].seconds(cal) == delta);
        if regular {
            if delta % 86400 == 0 {
                format!("{}DY", delta / 86400)
            } else if delta % 3600 == 0 {
                format!("{}HR", delta / 3600)
            } else {
                format!("{}MN", delta / 60)
            }
        } else {
            // GrADS の月加算は月末を翌月に繰り越す。1～28日なら曖昧さがない。
            let months = |s: Stamp| i64::from(s.year) * 12 + i64::from(s.month);
            let step = months(times[1]) - months(t);
            ensure!(
                t.day <= 28
                    && step > 0
                    && step <= i32::MAX as i64
                    && times.iter().enumerate().all(|(i, &s)| {
                        i32::try_from(i as i64 * step)
                            .ok()
                            .and_then(|n| t.add_months(n, cal).ok())
                            == Some(s)
                    }),
                "GrADS で表せない暦または時刻間隔です"
            );
            if step % 12 == 0 {
                format!("{}YR", step / 12)
            } else {
                format!("{step}MO")
            }
        }
    };
    let hhmm = if t.minute == 0 {
        format!("{:02}Z", t.hour)
    } else {
        format!("{:02}:{:02}Z", t.hour, t.minute)
    };
    Ok(format!(
        "TDEF {} LINEAR {hhmm}{:02}{}{:04} {step}\n",
        times.len(),
        t.day,
        MONTHS[t.month as usize - 1],
        t.year
    ))
}

fn names(grid: &Grid) -> Result<Vec<String>> {
    let mut used: HashSet<String> = ["global", "lon", "lat", "lev", "time"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let mut out = Vec::new();
    for (i, field) in grid.fields.iter().enumerate() {
        let original = &field.name;
        ensure!(
            !original.is_empty()
                && original
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                && !original.as_bytes()[0].is_ascii_digit(),
            "GrADS の変数名を確認してください"
        );
        let lower = original.to_ascii_lowercase();
        let valid = lower.len() <= 15
            && lower.as_bytes()[0].is_ascii_lowercase()
            && lower
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
        let mut name = if valid { lower } else { String::new() };
        if name.is_empty() || !used.insert(name.clone()) {
            let mut k = i + 1;
            loop {
                name = format!("v{k}");
                ensure!(name.len() <= 15, "GrADS の変数名を確認してください");
                if used.insert(name.clone()) {
                    break;
                }
                k = k
                    .checked_add(1)
                    .context("GrADS の変数名を確認してください")?;
            }
        }
        out.push(name);
    }
    Ok(out)
}

fn attribute(out: &mut String, name: &str, key: &str, value: &str) -> Result<()> {
    if !value.is_empty() {
        writeln!(out, "@ {name} String {key} {}", clean(value, 450))?;
    }
    Ok(())
}

fn bounds(out: &mut String, axis: &str, n: usize, values: &[[f64; 2]]) -> Result<()> {
    ensure!(
        values.is_empty()
            || (values.len() == n
                && values
                    .iter()
                    .all(|p| p[0].is_finite() && p[1].is_finite() && p[0] != p[1])),
        "GrADS の座標境界の形状が不正です"
    );
    // GrADS はコメントとして無視する。Viloka は元のセル境界を読み戻す。
    for (i, [a, b]) in values.iter().enumerate() {
        writeln!(out, "* viloka_bounds {axis} {i} {a:e} {b:e}")?;
    }
    Ok(())
}

fn descriptor(grid: &Grid, file: &str) -> Result<(String, String)> {
    ensure!(
        !grid.fields.is_empty()
            && !grid.lon.is_empty()
            && !grid.lat.is_empty()
            && grid
                .lon
                .iter()
                .chain(&grid.lat)
                .chain(&grid.levels)
                .all(|x| x.is_finite())
            && grid.lon.windows(2).all(|p| p[0] < p[1])
            && grid.lat.windows(2).all(|p| p[0] < p[1])
            && grid.lat.iter().all(|x| x.abs() <= 90.)
            && (grid.levels.len() < 2
                || grid.levels.windows(2).all(|p| if grid.z_down {
                    p[0] > p[1]
                } else {
                    p[0] < p[1]
                })),
        "GrADS の格子座標を確認してください"
    );
    let alias = names(grid)?;
    let mut head = format!("DSET ^{file}\nOPTIONS little_endian");
    if grid.calendar == Calendar::NoLeap {
        head.push_str(" 365_day_calendar");
    }
    head.push('\n');
    let mut body = String::new();
    let title = clean(&grid.title, 180);
    writeln!(
        body,
        "TITLE {}",
        if title.is_empty() {
            "Viloka calculated data"
        } else {
            &title
        }
    )?;
    axis(&mut body, "XDEF", &grid.lon)?;
    axis(&mut body, "YDEF", &grid.lat)?;
    if grid.levels.is_empty() {
        axis(&mut body, "ZDEF", &[1.])?;
    } else {
        axis(&mut body, "ZDEF", &grid.levels)?;
    }
    body.push_str(&clock(grid)?);
    writeln!(body, "VARS {}", grid.fields.len())?;
    for (f, name) in grid.fields.iter().zip(&alias) {
        writeln!(
            body,
            "{name} {} 99 {}",
            grid.levels.len(),
            clean(&f.long_name, 130)
        )?;
    }
    body.push_str("ENDVARS\n");
    body.push_str("* Viloka export\n");
    attribute(&mut body, "global", "viloka_format", "1")?;
    bounds(&mut body, "lon", grid.lon.len(), &grid.bounds_lon)?;
    bounds(&mut body, "lat", grid.lat.len(), &grid.bounds_lat)?;
    bounds(&mut body, "lev", grid.levels.len(), &grid.bounds_z)?;
    bounds(&mut body, "time", grid.times.len(), &grid.bounds_time)?;
    if grid.times.is_empty() {
        body.push_str("* TDEF is a required placeholder. The source has no time axis.\n");
        attribute(&mut body, "global", "viloka_time_axis", "absent")?;
    }
    if !grid.levels.is_empty() {
        attribute(&mut body, "lev", "units", &grid.z_unit)?;
        attribute(
            &mut body,
            "lev",
            "positive",
            if grid.z_down { "down" } else { "up" },
        )?;
    }
    attribute(&mut body, "global", "source", &grid.source)?;
    attribute(&mut body, "global", "history", &grid.history)?;
    if let Some(a) = &grid.attribution {
        attribute(&mut body, "global", "attribution", a)?;
    }
    for (f, name) in grid.fields.iter().zip(&alias) {
        attribute(&mut body, name, "viloka_name", &f.name)?;
        attribute(&mut body, name, "long_name", &f.long_name)?;
        attribute(&mut body, name, "standard_name", &f.standard_name)?;
        attribute(&mut body, name, "units", &f.units)?;
        attribute(&mut body, name, "cell_methods", &f.cell_methods)?;
    }
    Ok((head, body))
}

pub(crate) struct Writer {
    buf: Vec<u8>,
    ctl: File,
    dat: File,
    head: String,
    body: String,
    missing: Missing,
    seen: Vec<bool>,
    nz: usize,
    nv: usize,
    cells: usize,
    bytes: u64,
}

impl Writer {
    pub(crate) fn create(
        tmp_ctl: &NamedTempFile,
        tmp_dat: &NamedTempFile,
        dat_path: &Path,
        grid: &Grid,
    ) -> Result<Self> {
        let file = dat_path
            .file_name()
            .and_then(|n| n.to_str())
            .context("GrADS のデータ名に空白や制御文字を使えません")?;
        ensure!(
            !file.is_empty()
                && !file
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control() || c == '%' || c == '^'),
            "GrADS のデータ名に空白や制御文字を使えません"
        );
        let (head, body) = descriptor(grid, file)?;
        let cells = grid
            .nx()
            .checked_mul(grid.ny())
            .context("GrADS のデータサイズが大きすぎます")?;
        let planes = grid
            .nt()
            .checked_mul(grid.nz())
            .and_then(|n| n.checked_mul(grid.fields.len()))
            .context("GrADS のデータサイズが大きすぎます")?;
        let bytes = planes
            .checked_mul(cells)
            .and_then(|n| n.checked_mul(4))
            .and_then(|n| u64::try_from(n).ok())
            .context("GrADS のデータサイズが大きすぎます")?;
        let mut seen = Vec::new();
        seen.try_reserve_exact(planes)
            .context("GrADS のデータサイズが大きすぎます")?;
        seen.resize(planes, false);
        let dat = tmp_dat.reopen()?;
        dat.set_len(bytes)?;
        Ok(Self {
            // 直接アクセスの配置は変えず、大きい面の書き込み回数を減らす。
            buf: vec![0; cells.min(65_536) * 4],
            ctl: tmp_ctl.reopen()?,
            dat,
            head,
            body,
            missing: Missing::new(),
            seen,
            nz: grid.nz(),
            nv: grid.fields.len(),
            cells,
            bytes,
        })
    }

    pub(crate) fn write(
        &mut self,
        grid: &Grid,
        t: usize,
        z: usize,
        var: usize,
        values: &[f32],
    ) -> Result<()> {
        ensure!(
            t < grid.nt()
                && grid
                    .nt()
                    .checked_mul(self.nv)
                    .and_then(|n| n.checked_mul(self.nz))
                    == Some(self.seen.len())
                && grid.nz() == self.nz
                && grid.fields.len() == self.nv
                && z < self.nz
                && var < self.nv
                && values.len() == self.cells,
            "GrADS の格子面の形状が一致しません"
        );
        let i = (t * self.nv + var) * self.nz + z;
        ensure!(!self.seen[i], "GrADS の格子面が重複しています");
        let buf = &mut self.buf;
        let mut offset = i as u64 * self.cells as u64 * 4;
        for part in values.chunks(buf.len() / 4) {
            let bytes = &mut buf[..part.len() * 4];
            for (&x, dst) in part.iter().zip(bytes.as_chunks_mut::<4>().0) {
                self.missing.observe(x);
                dst.copy_from_slice(&if x.is_finite() { x } else { f32::NAN }.to_le_bytes());
            }
            self.dat.write_all_at(bytes, offset)?;
            offset += bytes.len() as u64;
        }
        self.seen[i] = true;
        Ok(())
    }

    pub(crate) fn finish(mut self) -> Result<()> {
        ensure!(
            self.seen.iter().all(|&v| v),
            "GrADS の格子面が不足しています"
        );
        let undef = self.missing.value()?;
        if self.missing.present {
            let mut buf = [0u8; 64 * 1024];
            let mut offset = 0;
            while offset < self.bytes {
                let n = ((self.bytes - offset) as usize).min(buf.len());
                self.dat.read_exact_at(&mut buf[..n], offset)?;
                let mut changed = false;
                for bytes in buf[..n].as_chunks_mut::<4>().0 {
                    if !f32::from_le_bytes(*bytes).is_finite() {
                        bytes.copy_from_slice(&undef.to_le_bytes());
                        changed = true;
                    }
                }
                if changed {
                    self.dat.write_all_at(&buf[..n], offset)?;
                }
                offset += n as u64;
            }
        }
        write!(
            self.ctl,
            "{}UNDEF {:.17e}\n{}",
            self.head,
            f64::from(undef),
            self.body
        )?;
        self.ctl.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::data::Field;

    fn grid() -> Grid {
        let t = Stamp::new(2020, 1, 1, 12, 30, 0, Calendar::Gregorian).unwrap();
        Grid {
            lon: vec![10., 12., 15.],
            lat: vec![-10., 10.],
            levels: vec![1000., 850.],
            bounds_lon: vec![[9., 11.], [11., 13.5], [13.5, 16.5]],
            bounds_lat: vec![[-20., 0.], [0., 20.]],
            bounds_z: vec![[925., 1075.], [775., 925.]],
            bounds_time: vec![
                [
                    t.seconds(Calendar::Gregorian) as f64 - 43200.,
                    t.seconds(Calendar::Gregorian) as f64 + 43200.,
                ],
                [
                    t.seconds(Calendar::Gregorian) as f64 + 43200.,
                    t.seconds(Calendar::Gregorian) as f64 + 129600.,
                ],
            ],
            z_unit: "hPa".into(),
            z_down: true,
            times: vec![t, t.add_seconds(86400, Calendar::Gregorian).unwrap()],
            fields: vec![
                Field {
                    name: "q_prime".into(),
                    long_name: "Specific humidity anomaly".into(),
                    units: "kg kg-1".into(),
                    cell_methods: "time: mean".into(),
                    ..Default::default()
                },
                Field {
                    name: "T".into(),
                    long_name: "Air temperature".into(),
                    units: "K".into(),
                    standard_name: "air_temperature".into(),
                    ..Default::default()
                },
            ],
            title: "Test".into(),
            ..Default::default()
        }
    }

    fn values(t: usize, z: usize, var: usize) -> Vec<f32> {
        if t == 0 && z == 0 && var == 0 {
            return vec![
                0.,
                9999.,
                f32::NAN,
                f32::INFINITY,
                -2f32.powi(100),
                f32::MAX,
            ];
        }
        (0..6)
            .map(|i| (1000 * t + 100 * var + 10 * z + i) as f32)
            .collect()
    }

    #[test]
    fn out_of_order_roundtrip_and_missing_collision() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let ctl_path = dir.path().join("result.ctl");
        let dat_path = dir.path().join("result.dat");
        let ctl = NamedTempFile::new_in(dir.path())?;
        let dat = NamedTempFile::new_in(dir.path())?;
        let grid = grid();
        let mut writer = Writer::create(&ctl, &dat, &dat_path, &grid)?;
        for t in (0..grid.nt()).rev() {
            for z in (0..grid.nz()).rev() {
                for var in (0..grid.fields.len()).rev() {
                    writer.write(&grid, t, z, var, &values(t, z, var))?;
                }
            }
        }
        assert!(writer.write(&grid, 0, 0, 0, &values(0, 0, 0)).is_err());
        writer.finish()?;
        ctl.persist(&ctl_path)?;
        dat.persist(&dat_path)?;
        // OpenGrADS がある環境では実際の GrADS からも確認できる。
        if let Some(grads) = std::env::var_os("VILOKA_TEST_GRADS") {
            let script = "'open result.ctl'\n'set gxout print'\n'set x 2'\n'set y 1'\n'set z 2'\n'set t 2'\n'd v1'\nsay result\n'd t'\nsay result\n'quit'\n";
            std::fs::write(dir.path().join("verify.gs"), script)?;
            let out = std::process::Command::new(grads)
                .current_dir(dir.path())
                .env("HOME", dir.path())
                .env("TMPDIR", dir.path())
                .args(["-blc", "run verify.gs"])
                .output()?;
            let text = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                out.status.success()
                    && text.lines().any(|s| s.trim() == "1011")
                    && text.lines().any(|s| s.trim() == "1111"),
                "{text}\n{}",
                std::fs::read_to_string(&ctl_path)?
            );
        }
        let mut fields = crate::open_file(&ctl_path)?;
        assert_eq!(fields.len(), 2);
        for (var, source) in fields.iter_mut().enumerate() {
            assert_eq!(source.meta.name, grid.fields[var].name);
            assert_eq!(source.meta.units, grid.fields[var].units);
            assert_eq!(source.meta.standard_name, grid.fields[var].standard_name);
            assert_eq!(&*source.meta.times, &grid.times);
            assert_eq!(source.meta.levels, grid.levels);
            assert_eq!(source.meta.lon, grid.lon);
            assert_eq!(source.meta.lat, grid.lat);
            assert_eq!(source.meta.bounds_lon, grid.bounds_lon);
            assert_eq!(source.meta.bounds_lat, grid.bounds_lat);
            assert_eq!(source.meta.bounds_z, grid.bounds_z);
            assert_eq!(source.meta.bounds_time, grid.bounds_time);
            assert_eq!(source.meta.cell_methods, grid.fields[var].cell_methods);
            for t in 0..grid.nt() {
                for z in 0..grid.nz() {
                    let got = source.read(t, z)?;
                    for (&a, b) in got.iter().zip(values(t, z, var)) {
                        if b.is_finite() {
                            assert_eq!(a.to_bits(), b.to_bits());
                        } else {
                            assert!(a.is_nan());
                        }
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn static_axis_and_invalid_inputs() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let ctl_path = dir.path().join("static.ctl");
        let dat_path = dir.path().join("static.dat");
        let ctl = NamedTempFile::new_in(dir.path())?;
        let dat = NamedTempFile::new_in(dir.path())?;
        let mut grid = grid();
        grid.times.clear();
        grid.levels.clear();
        grid.bounds_time.clear();
        grid.bounds_z.clear();
        grid.z_unit.clear();
        grid.z_down = false;
        let mut writer = Writer::create(&ctl, &dat, &dat_path, &grid)?;
        for var in 0..grid.fields.len() {
            writer.write(&grid, 0, 0, var, &[1.; 6])?;
        }
        writer.finish()?;
        ctl.persist(&ctl_path)?;
        dat.persist(&dat_path)?;
        for mut f in crate::open_file(&ctl_path)? {
            assert!(f.meta.times.is_empty() && f.meta.levels.is_empty());
            assert_eq!(&*f.read(0, 0)?, &[1.; 6]);
        }
        let a = NamedTempFile::new_in(dir.path())?;
        let b = NamedTempFile::new_in(dir.path())?;
        assert!(Writer::create(&a, &b, &dir.path().join("bad name.dat"), &grid).is_err());
        grid.times = vec![
            Stamp::default(),
            Stamp::default().add_seconds(61, Calendar::Gregorian)?,
        ];
        assert!(Writer::create(&a, &b, &dat_path, &grid).is_err());
        grid.times = vec![
            Stamp::default(),
            Stamp::default().add_seconds(86400, Calendar::Gregorian)?,
            Stamp::default().add_seconds(3 * 86400, Calendar::Gregorian)?,
        ];
        assert!(Writer::create(&a, &b, &dat_path, &grid).is_err());
        Ok(())
    }
}
