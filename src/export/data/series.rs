//! 時間を表示軸にした図は時系列全体で1回だけ計算する。層ごとの計算結果が
//! 多いときは一時ファイルを使い、全期間×全層をメモリに展開しない。
use super::Plane;
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    ops::Range,
    path::Path,
};

pub(super) enum Series {
    Memory(Vec<Vec<Plane>>),
    Disk {
        file: File,
        fields: usize,
        len: usize,
    },
}

const SHAPE: &str = "保存する格子の形状が一致しません";

impl Series {
    pub fn collect(
        pages: usize,
        fields: usize,
        len: usize,
        dir: &Path,
        limit: usize,
        mut fetch: impl FnMut(usize) -> Result<Vec<Plane>>,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Self> {
        let size = pages
            .checked_mul(fields)
            .and_then(|k| k.checked_mul(len))
            .and_then(|n| n.checked_mul(size_of::<f32>()))
            .context(SHAPE)?;
        // 単一断面なら描画用配列をそのまま共有できる。
        let mut series = if pages == 1 || size <= limit {
            Self::Memory(Vec::with_capacity(pages))
        } else {
            Self::Disk {
                file: tempfile::tempfile_in(dir)?,
                fields,
                len,
            }
        };
        let mut buffer = Vec::new();
        for i in 0..pages {
            check()?;
            let planes = fetch(i)?;
            ensure!(
                planes.len() == fields && planes.iter().all(|p| p.len() == len),
                "{SHAPE}"
            );
            match &mut series {
                Self::Memory(data) => data.push(planes),
                Self::Disk { file, .. } => {
                    for plane in planes {
                        for chunk in plane.chunks(16384) {
                            check()?;
                            buffer.clear();
                            buffer.extend(chunk.iter().flat_map(|x| x.to_ne_bytes()));
                            file.write_all(&buffer)?;
                        }
                    }
                }
            }
        }
        Ok(series)
    }

    pub fn part(
        &mut self,
        page: usize,
        range: Range<usize>,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Vec<Plane>> {
        match self {
            Self::Memory(data) => Ok(data[page]
                .iter()
                .map(|p| p[range.clone()].to_vec().into())
                .collect()),
            Self::Disk { file, fields, len } => {
                let mut out = Vec::with_capacity(*fields);
                for i in 0..*fields {
                    let index = (page * *fields + i) * *len + range.start;
                    file.seek(SeekFrom::Start((index * size_of::<f32>()) as u64))?;
                    let mut values = Vec::with_capacity(range.len());
                    let mut bytes = vec![0u8; 4 * range.len().min(16384)];
                    while values.len() < range.len() {
                        check()?;
                        let n = (4 * (range.len() - values.len())).min(bytes.len());
                        file.read_exact(&mut bytes[..n])?;
                        values.extend(
                            bytes[..n]
                                .as_chunks::<4>()
                                .0
                                .iter()
                                .copied()
                                .map(f32::from_ne_bytes),
                        );
                    }
                    out.push(values.into());
                }
                Ok(out)
            }
        }
    }
}
