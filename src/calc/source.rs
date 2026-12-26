//! 参照元は元の変数番号のまま読み、結果を通常の面として集計・描画に渡す。
use super::{Formula, coords::Common, eval::Evaluator};
use crate::{
    catalog::Catalog,
    model::{Plane, Reader, Source},
    store::Store,
    view::opened,
};
use anyhow::{Context, Result, ensure};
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
