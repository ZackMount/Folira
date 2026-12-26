use super::{CHUNK, Catalog, Error, Id, Outcome, RwLockReadGuard, Snapshot, VolumeId, Work};
use fs_query::volumes::MergedRows;
use std::{cell::RefCell, collections::HashMap};

pub(in crate::unified) struct PinnedRows {
    pub(super) rows: MergedRows,
    // One worker advances this cursor across the opening, batch and final checks.
    validation: RefCell<Option<Validation>>,
}

struct Validation {
    stamp: Snapshot,
    members: HashMap<VolumeId, Vec<u64>>,
}

impl PinnedRows {
    pub(super) fn new(rows: MergedRows) -> Self {
        Self {
            rows,
            validation: RefCell::new(None),
        }
    }

    pub(super) fn read<'a>(&self, work: &'a Work) -> Outcome<RwLockReadGuard<'a, Catalog>> {
        let mut c = work.acquire()?;
        let mut validation = self.validation.borrow_mut();
        let current = validation.as_ref().map_or(&work.snapshot, |v| &v.stamp);
        let Err(error) = work.jobs.check(&c, current) else {
            return Ok(c);
        };
        if !current.pinned
            || !current.revisions.iter().any(|rev| {
                c.index(rev.volume).is_some_and(|v| {
                    let now = v.revision();
                    now.0 == rev.index.0 && now.1 != rev.index.1
                })
            })
        {
            return Err(error);
        }
        // Ordinary exports still require exact revisions. Only the pinned list
        // can prove that an indexed write (e.g. our own temporary CSV) is unrelated.
        if validation.is_none() {
            drop(c);
            *validation = Some(Validation::build(work, &self.rows)?);
            c = work.acquire()?;
        }
        let state = validation.as_mut().expect("membership initialized");
        state.validate(work, &c)?;
        Ok(c)
    }
}

impl Validation {
    fn build(work: &Work, rows: &MergedRows) -> Outcome<Self> {
        let mut members = HashMap::<VolumeId, Vec<u64>>::new();
        // The immutable source arrays need no catalog lock. Allocate one bit
        // per slot, once, only if the index actually changes during export.
        let mut cancelled = false;
        rows.for_each_source(|volume, ids| {
            let bits = members.entry(volume).or_default();
            for chunk in ids.chunks(CHUNK) {
                if work.cancelled() {
                    cancelled = true;
                    return;
                }
                for &Id(id) in chunk {
                    let slot = id as usize / 64;
                    if slot >= bits.len() {
                        bits.resize(slot + 1, 0);
                    }
                    bits[slot] |= 1 << (id % 64);
                }
            }
        });
        if cancelled {
            return Err(Error::Cancelled);
        }
        Ok(Self {
            stamp: work.snapshot.clone(),
            members,
        })
    }

    fn validate(&mut self, work: &Work, c: &Catalog) -> Outcome<()> {
        for rev in &mut self.stamp.revisions {
            let index = c.index(rev.volume).ok_or(Error::Stale)?;
            if rev.index == index.revision() {
                continue;
            }
            let changes = index.dirty_since(rev.index).ok_or(Error::Stale)?;
            if let Some(bits) = self.members.get(&rev.volume)
                && changes.iter().any(|id| {
                    bits.get(id.0 as usize / 64)
                        .is_some_and(|word| word & (1 << (id.0 % 64)) != 0)
                })
            {
                return Err(Error::Stale);
            }
            // Only advance a completely covered, disjoint generation range.
            // Policy, volume identity, access, and Trash checks still apply.
            rev.index = index.revision();
        }
        work.jobs.check(c, &self.stamp)
    }
}
