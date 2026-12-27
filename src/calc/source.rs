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

// 各入力を最後に使ってから1回だけキャッシュを無効化する。同じ中間結果を
// 多数の式で共有しても、再集計時に参照経路の数だけ同じ処理を繰り返さない。
struct Cached {
    store: Store,
    dirty: bool,
}

#[derive(Clone)]
struct Shared(Arc<Mutex<Cached>>);
impl Shared {
    fn new(store: Store) -> Self {
        Self(Arc::new(Mutex::new(Cached { store, dirty: true })))
    }
    fn access<T>(&self, op: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
        let mut cached = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("変数の読み取りを再開できません"))?;
        cached.dirty = true;
        op(&mut cached.store)
    }
}
impl Reader for Shared {
    fn read(&mut self, t: usize, z: usize) -> Result<Plane> {
        self.access(|store| store.read_for_display(t, z))
    }
    fn clear_cache(&mut self) {
        if let Ok(mut cache) = self.0.lock()
            && std::mem::take(&mut cache.dirty)
        {
            cache.store.clear_stats()
        }
    }
    fn read_rows(&mut self, t: usize, z: usize, rows: Range<usize>) -> Result<Option<Plane>> {
        self.access(|store| store.rows(t, z, rows)).map(Some)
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
            visit(&mut raw.store)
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
    fn intermediate(&self, id: usize, plain: &mut Store, visit: impl FnOnce(&mut Store)) {
        // 末端にあった場が次の操作では中間入力になる（逆方向も同じ）。
        if let Some(handle) = self.0.iter().find(|s| s.id == id) {
            if let Ok(mut local) = handle.reader.0.lock() {
                visit(&mut local.store)
            }
        } else {
            visit(plain)
        }
    }
    pub(crate) fn transfer_step(
        &self,
        previous: &Self,
        dst: (usize, &mut Store),
        src: (usize, &mut Store),
    ) {
        previous.intermediate(src.0, src.1, |old| {
            self.intermediate(dst.0, dst.1, |new| {
                if old.meta == new.meta && old.paths == new.paths {
                    new.take_planes(old);
                    new.set_budget(self.budget());
                }
            });
        });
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
                    let reader = Shared::new(Store::new(original, None));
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
            input.reader.0.lock().unwrap().store.set_budget(budget);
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

// 1つの元変数を主変数・等値線・複数の中間結果から参照できるようにする。
// 時刻を間引く前の格子を共有し、表示用の座標合わせは最後にだけ行う。
struct Offset {
    start: usize,
    reader: Shared,
}
impl Reader for Offset {
    fn read(&mut self, t: usize, z: usize) -> Result<Plane> {
        self.reader.read(t + self.start, z)
    }
    fn read_rows(&mut self, t: usize, z: usize, rows: Range<usize>) -> Result<Option<Plane>> {
        self.reader.read_rows(t + self.start, z, rows)
    }
    fn clear_cache(&mut self) {
        self.reader.clear_cache()
    }
}

struct Bank {
    fields: Vec<crate::model::Meta>,
    handles: Vec<Option<Input>>,
    budget: usize,
}

impl Bank {
    fn new(c: &mut Catalog, ids: &std::collections::BTreeSet<usize>, archive: bool) -> Self {
        let mut bank = Self {
            fields: Vec::new(),
            handles: Vec::new(),
            budget: (128 * 1024 * 1024).min(crate::runtime::time_cache_limit()) / ids.len().max(1),
        };
        for (i, mut src) in std::mem::take(&mut c.fields).into_iter().enumerate() {
            let range = if archive {
                0..src.meta.nt()
            } else {
                c.periods[i].clone()
            };
            if ids.contains(&i) {
                let mut m = opened(&src.meta, range.clone());
                m.area.clone_from(&src.meta.area);
                bank.fields.push(m);
                src = bank.share(i, src, range.start);
            } else {
                bank.fields.push(Default::default());
                bank.handles.push(None);
            }
            c.fields.push(src);
        }
        bank
    }
    fn share(&mut self, id: usize, src: Source, start: usize) -> Source {
        let raw = Source {
            meta: src.meta.clone(),
            paths: src.paths.clone(),
            reader: src.reader,
        };
        let mut store = Store::new(raw, None);
        store.set_budget(self.budget);
        let reader = Shared::new(store);
        self.handles.push(Some(Input {
            id,
            start,
            reader: reader.clone(),
        }));
        Source {
            reader: Box::new(reader),
            ..src
        }
    }
    fn input(&self, id: usize) -> Result<Input> {
        self.handles
            .get(id)
            .and_then(|x| x.clone())
            .context("計算結果の参照元を確認してください")
    }
    fn source(
        &self,
        c: &Catalog,
        id: usize,
        window: Option<[crate::time::Stamp; 2]>,
    ) -> Result<Source> {
        let Input { reader, start, .. } = self.input(id)?;
        let (meta, range) = super::plan::scoped(&self.fields[id], window)?;
        Ok(Source {
            meta,
            paths: c.fields[id].paths.clone(),
            reader: Box::new(Offset {
                start: start + range.start,
                reader,
            }),
        })
    }
    fn push(&mut self, c: &mut Catalog, src: Source, keep: bool) {
        let slot = c.fields.len();
        c.periods.push(0..src.meta.nt());
        if keep {
            self.fields.push(src.meta.clone());
            c.fields.push(self.share(slot, src, 0));
        } else {
            self.fields.push(Default::default());
            self.handles.push(None);
            c.fields.push(src);
        }
    }
    fn build(
        &self,
        c: &Catalog,
        step: &super::plan::Step,
        generation: Option<Arc<AtomicU64>>,
        reference: Option<Source>,
    ) -> Result<Source> {
        use super::plan::Step;
        match step {
            Step::Formula(f) => {
                let (common, program, meta) = f.plan(&self.fields)?;
                let inputs = Operands(
                    f.ids
                        .iter()
                        .map(|&i| self.input(i))
                        .collect::<Result<_>>()?,
                );
                let mut seen = std::collections::HashSet::new();
                let paths = f
                    .ids
                    .iter()
                    .flat_map(|&i| &c.fields[i].paths)
                    .filter(|p| seen.insert(*p))
                    .cloned()
                    .collect();
                let reader = Box::new(Computed {
                    common,
                    program,
                    inputs,
                    generation,
                });
                Ok(Source {
                    meta,
                    paths,
                    reader,
                })
            }
            Step::Analysis { op, inputs, window } => {
                let fields = inputs
                    .iter()
                    .map(|&id| self.source(c, id, *window))
                    .collect::<Result<Vec<_>>>()?;
                op.source(fields, generation)
            }
            Step::Process(id, op) => {
                op.source_with_reference(self.source(c, *id, None)?, reference, generation)
            }
            Step::Named(id, name) => {
                let mut src = self.source(c, *id, None)?;
                src.meta = super::plan::named_meta(src.meta, name);
                Ok(src)
            }
        }
    }
}

impl super::Plan {
    pub(crate) fn attach(
        &self,
        c: &mut Catalog,
        generation: Option<Arc<AtomicU64>>,
        archive: bool,
        reference: Option<Catalog>,
    ) -> Result<Operands> {
        self.validate(c.fields.len())?;
        let used = self
            .steps
            .iter()
            .flat_map(|s| s.inputs().iter().copied())
            .collect::<std::collections::BTreeSet<_>>();
        let mut bank = Bank::new(c, &used, archive);
        // 登録された気候値の参照ファイルがあれば、参照する段階の直前まで同じ式を適用。
        let mut reference = reference
            .map(|mut cat| {
                self.validate(cat.fields.len())?;
                let readers = Bank::new(&mut cat, &used, true);
                Ok::<_, anyhow::Error>((cat, readers))
            })
            .transpose()?;
        let last = self
            .steps
            .iter()
            .rposition(|s| matches!(s,super::plan::Step::Process(_,p) if p.needs_reference()));
        for (i, step) in self.steps.iter().enumerate() {
            let keep = used.contains(&(self.raw + i));
            let reference_input = if let (Some((cat, readers)), super::plan::Step::Process(id, p)) =
                (&reference, step)
                && p.needs_reference()
            {
                Some(readers.source(cat, *id, None)?)
            } else {
                None
            };
            let src = bank.build(c, step, generation.clone(), reference_input)?;
            bank.push(c, src, keep);
            if let Some((cat, readers)) = &mut reference
                && last.is_some_and(|n| i < n)
            {
                let src = readers.build(cat, step, generation.clone(), None)?;
                readers.push(cat, src, keep);
            }
        }
        Ok(Operands(bank.handles.into_iter().flatten().collect()))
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
                reader: Shared::new(raw),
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
