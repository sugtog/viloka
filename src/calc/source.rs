//! 参照元は元の変数番号のまま読み、結果を通常の面として集計・描画に渡す。
use super::{Formula, coords::Common, eval::Evaluator};
use crate::{
    catalog::Catalog,
    model::{Plane, Reader, Source},
    store::Store,
    view::opened,
};
use anyhow::{Context, Result, ensure};
use std::ops::Range;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};

#[derive(Clone)]
struct Shared(Arc<Mutex<Store>>);
impl Reader for Shared {
    fn read(&mut self, t: usize, z: usize) -> Result<Plane> {
        self.0
            .lock()
            .map_err(|_| anyhow::anyhow!("変数の読み取りを再開できません"))?
            .read_for_display(t, z)
    }

    fn clear_cache(&mut self) {
        if let Ok(mut store) = self.0.lock() {
            store.clear_stats();
        }
    }

    fn read_rows(&mut self, t: usize, z: usize, rows: Range<usize>) -> Result<Option<Plane>> {
        self.0
            .lock()
            .map_err(|_| anyhow::anyhow!("変数の読み取りを再開できません"))?
            .rows(t, z, rows)
            .map(Some)
    }
}
#[derive(Clone)]
struct Input {
    id: usize,
    start: usize,
    reader: Shared,
}
#[derive(Clone, Default)]
pub(crate) struct Operands(Vec<Input>);

impl Operands {
    // 数式を表示しているときは入力専用の Store、通常表示では元の Store。
    fn with_source(&self, id: usize, plain: &mut Store, visit: impl FnOnce(&mut Store)) {
        if self.0.is_empty() {
            visit(plain);
        } else if let Some(s) = self.0.iter().find(|s| s.id == id)
            && let Ok(mut raw) = s.reader.0.lock()
        {
            visit(&mut raw)
        }
    }

    // 式の切替時に、同一入力の元格子だけを新しい読み取り先へ移す。
    pub(crate) fn transfer(
        &self,
        previous: &Self,
        new_stores: &mut [Store],
        old_stores: &mut [Store],
    ) {
        let budget = self.budget();
        for (id, (new, old)) in new_stores.iter_mut().zip(old_stores).enumerate() {
            previous.with_source(id, old, |src| {
                self.with_source(id, new, |dst| {
                    if src.paths == dst.paths && src.meta == dst.meta {
                        dst.take_planes(src);
                        dst.set_budget(budget);
                    }
                })
            });
        }
    }
    fn budget(&self) -> usize {
        (96 * 1024 * 1024).min(crate::runtime::time_cache_limit()) / self.0.len().max(1)
    }
}
struct Computed {
    common: Common,
    program: Evaluator,
    inputs: Operands,
    generation: Option<Arc<AtomicU64>>,
}

impl Reader for Computed {
    fn read(&mut self, t: usize, z: usize) -> Result<Plane> {
        let generation = || self.generation.as_ref().map(|a| a.load(Ordering::Acquire));
        let id = generation();
        self.program.read(
            t,
            z,
            &mut |field, t, z| {
                let (i, k) = self.common.source(field, t, z)?;
                let input = self
                    .inputs
                    .0
                    .iter_mut()
                    .find(|s| s.id == field)
                    .context("数式の参照元がありません")?;
                input.reader.read(input.start + i, k)
            },
            &mut || {
                ensure!(generation() == id, "中止しました");
                Ok(())
            },
        )
    }

    fn clear_cache(&mut self) {
        self.program.clear_cache();
        for input in &mut self.inputs.0 {
            input.reader.clear_cache();
        }
    }

    fn read_rows(&mut self, t: usize, z: usize, rows: Range<usize>) -> Result<Option<Plane>> {
        if !self.program.pointwise() {
            return Ok(None);
        }
        let generation = || self.generation.as_ref().map(|a| a.load(Ordering::Acquire));
        let id = generation();
        self.program.read_rows(
            t,
            z,
            rows.clone(),
            &mut |field, t, z| {
                let (i, k) = self.common.source(field, t, z)?;
                let input = self
                    .inputs
                    .0
                    .iter_mut()
                    .find(|s| s.id == field)
                    .context("数式の参照元がありません")?;
                input
                    .reader
                    .read_rows(input.start + i, k, rows.clone())?
                    .context("緯度行を読み取れません")
            },
            &mut || {
                ensure!(generation() == id, "中止しました");
                Ok(())
            },
        )
    }
}

impl Formula {
    /// 表示側の元の Description とデータ側の入力ファイルは変更しない。
    /// 表示対象と同じ番号に置くのは、この式を処理する専用の Catalog 内だけ。
    pub(crate) fn attach(
        &self,
        c: &mut Catalog,
        slot: usize,
        generation: Option<Arc<AtomicU64>>,
        archive: bool,
    ) -> Result<Operands> {
        ensure!(slot < c.fields.len(), "数式の表示対象がありません");
        let fields = c
            .fields
            .iter()
            .zip(&c.periods)
            .enumerate()
            .map(|(id, (s, p))| {
                if !self.ids.contains(&id) {
                    return Default::default();
                }
                let mut m = if archive {
                    s.meta.clone()
                } else {
                    opened(&s.meta, p.clone())
                };
                m.area.clone_from(&s.meta.area);
                m
            })
            .collect::<Vec<_>>();
        let (common, program, meta) = self.plan(&fields)?;
        let mut inputs = Vec::new();
        let mut paths = Vec::new();
        let mut seen = std::collections::HashSet::new();
        c.fields = std::mem::take(&mut c.fields)
            .into_iter()
            .enumerate()
            .map(|(id, mut source)| {
                if self.ids.contains(&id) {
                    paths.extend(
                        source
                            .paths
                            .iter()
                            .filter(|p| seen.insert((*p).clone()))
                            .cloned(),
                    );
                    let mut meta = source.meta.clone();
                    meta.area = vec![];
                    let original = Source {
                        meta,
                        paths: source.paths.clone(),
                        reader: source.reader,
                    };
                    let reader = Shared(Arc::new(Mutex::new(Store::new(original, None))));
                    inputs.push(Input {
                        id,
                        start: if archive { 0 } else { c.periods[id].start },
                        reader: reader.clone(),
                    });
                    source.reader = Box::new(reader);
                }
                source
            })
            .collect();
        let inputs = Operands(inputs);
        let budget = inputs.budget();
        for input in &inputs.0 {
            input.reader.0.lock().unwrap().set_budget(budget);
        }
        c.periods[slot] = 0..meta.nt();
        c.fields[slot] = Source {
            meta,
            paths,
            reader: Box::new(Computed {
                common,
                program,
                inputs: inputs.clone(),
                generation,
            }),
        };
        Ok(inputs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        calc::{Binary, Expr},
        model::Meta,
        time::{Calendar, Stamp},
    };
    use std::sync::atomic::AtomicUsize;

    struct InputReader {
        full: Arc<AtomicUsize>,
        bands: Arc<AtomicUsize>,
        parts: Arc<AtomicUsize>,
    }
    impl Reader for InputReader {
        fn read(&mut self, _: usize, _: usize) -> Result<Plane> {
            self.full.fetch_add(1, Ordering::Relaxed);
            Ok(vec![0., 1., 2., 3., f32::NAN, 5., 6., 7., 8.].into())
        }

        fn read_rows(&mut self, _t: usize, _z: usize, rows: Range<usize>) -> Result<Option<Plane>> {
            self.bands.fetch_add(1, Ordering::Relaxed);
            let all = [0., 1., 2., 3., f32::NAN, 5., 6., 7., 8.];
            Ok(Some(all[rows.start * 3..rows.end * 3].to_vec().into()))
        }

        fn source_part(&self, _: usize, _: usize) -> Option<&[std::path::PathBuf]> {
            self.parts.fetch_add(1, Ordering::Relaxed);
            None
        }
    }

    #[test]
    fn computed_reads_pointwise_bands_and_preserves_full_values() -> Result<()> {
        let m = Meta {
            name: "t".into(),
            units: "degC".into(),
            lon: vec![0., 1., 2.],
            lat: vec![-1., 0., 1.],
            times: vec![Stamp::default().add_seconds(0, Calendar::default())?].into(),
            ..Meta::default()
        };
        let full = Arc::new(AtomicUsize::new(0));
        let bands = Arc::new(AtomicUsize::new(0));
        let parts = Arc::new(AtomicUsize::new(0));
        let reader = InputReader {
            full: full.clone(),
            bands: bands.clone(),
            parts: parts.clone(),
        };
        let raw = Store::new(
            Source {
                meta: m.clone(),
                paths: vec!["input.nc".into()],
                reader: Box::new(reader),
            },
            None,
        );
        let tree = Expr::Binary(
            Binary::Add,
            Box::new(Expr::Field(0)),
            Box::new(Expr::Field(0)),
        );
        let common = super::super::coords::common(std::slice::from_ref(&m), &[0])?;
        let program = Evaluator::new(&tree, std::slice::from_ref(&m), &common.grid, 1, 0)?;
        let mut computed = Computed {
            common,
            program,
            inputs: Operands(vec![Input {
                id: 0,
                start: 0,
                reader: Shared(Arc::new(Mutex::new(raw))),
            }]),
            generation: None,
        };
        let part = computed.read_rows(0, 0, 1..3)?.unwrap();
        assert_eq!(full.load(Ordering::Relaxed), 0);
        assert_eq!(bands.load(Ordering::Relaxed), 1);
        let all = computed.read(0, 0)?;
        assert!(
            part.iter()
                .zip(&all[3..])
                .all(|(a, b)| a.to_bits() == b.to_bits())
        );
        assert_eq!(full.load(Ordering::Relaxed), 1);
        computed.clear_cache();
        computed.clear_cache();
        // 参照元にファイルがあっても、ディスク索引のない Store は全時刻を走査しない。
        assert_eq!(parts.load(Ordering::Relaxed), 0);
        computed.read_rows(0, 0, 1..3)?;
        assert_eq!(bands.load(Ordering::Relaxed), 2);
        Ok(())
    }
}
