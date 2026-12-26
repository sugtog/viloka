//! Viloka が書いた GRIB2 のローカル節。物理量の名称・単位と元の時刻ラベルを保持する。
use crate::{
    model::Meta,
    time::{Calendar, Stamp},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::os::fd::RawFd;

pub(crate) const MAGIC: &[u8] = b"Viloka\0GRIB2\x01";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Local {
    pub name: String,
    pub long_name: String,
    pub standard_name: String,
    pub units: String,
    pub cell_methods: String,
    pub derived: bool,
    pub z_unit: String,
    pub z_down: bool,
    pub level: Option<f64>,
    pub level_bounds: Option<[f64; 2]>,
    pub time: Stamp,
    pub time_bounds: Option<[f64; 2]>,
    pub lon_bounds: Vec<[f64; 2]>,
    pub lat_bounds: Vec<[f64; 2]>,
    pub title: String,
    pub source: String,
    pub history: String,
    pub attribution: Option<String>,
}

impl Local {
    // Viloka の共通格子では気圧を hPa に正規化する。
    pub(crate) fn level(&self) -> Option<(f64, Option<[f64; 2]>)> {
        let factor = if self.z_unit.eq_ignore_ascii_case("Pa") {
            0.01
        } else {
            1.
        };
        self.level
            .map(|v| (v * factor, self.level_bounds.map(|p| p.map(|x| x * factor))))
    }

    pub(crate) fn meta(&self) -> Meta {
        Meta {
            name: self.name.clone(),
            long_name: self.long_name.clone(),
            standard_name: self.standard_name.clone(),
            units: self.units.clone(),
            cell_methods: self.cell_methods.clone(),
            z_unit: if self.level.is_none() {
                String::new()
            } else if matches!(
                self.z_unit.to_ascii_lowercase().as_str(),
                "pa" | "hpa" | "mb" | "mbar"
            ) {
                "hPa".into()
            } else {
                self.z_unit.clone()
            },
            z_down: self.level.is_some()
                && (self.z_down
                    || matches!(
                        self.z_unit.to_ascii_lowercase().as_str(),
                        "pa" | "hpa" | "mb" | "mbar"
                    )),
            calendar: Calendar::Gregorian,
            bounds_lon: self.lon_bounds.clone(),
            bounds_lat: self.lat_bounds.clone(),
            ..Default::default()
        }
    }
}

fn read_at(fd: RawFd, mut offset: i64, mut bytes: &mut [u8]) -> std::io::Result<()> {
    while !bytes.is_empty() {
        // pread は ecCodes が使用中の FILE の位置を変更しない。
        let n = unsafe { libc::pread(fd, bytes.as_mut_ptr().cast(), bytes.len(), offset) };
        if n < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        let (_, tail) = bytes.split_at_mut(n as usize);
        bytes = tail;
        offset += n as i64;
    }
    Ok(())
}

pub(crate) fn read(fd: RawFd, offset: i64) -> Result<Option<Local>> {
    let mut head = [0u8; 16];
    read_at(fd, offset, &mut head)?;
    if &head[..4] != b"GRIB" || head[7] != 2 {
        return Ok(None);
    }
    let mut section = [0u8; 5];
    read_at(fd, offset + 16, &mut section)?;
    let n = u32::from_be_bytes(section[..4].try_into()?) as i64;
    if section[4] != 1 || n < 21 {
        return Ok(None);
    }
    read_at(fd, offset + 16 + n, &mut section)?;
    let size = u32::from_be_bytes(section[..4].try_into()?) as usize;
    if section[4] != 2 || size < 5 + MAGIC.len() {
        return Ok(None);
    }
    let mut magic = vec![0; MAGIC.len()];
    read_at(fd, offset + 16 + n + 5, &mut magic)?;
    if magic != MAGIC {
        return Ok(None);
    }
    ensure!(
        size <= 16 * 1024 * 1024,
        "Viloka GRIB2 ローカル節が大きすぎます"
    );
    let mut bytes = vec![0; size - 5 - MAGIC.len()];
    read_at(fd, offset + 16 + n + 5 + MAGIC.len() as i64, &mut bytes)?;
    Ok(Some(serde_json::from_slice(&bytes)?))
}
