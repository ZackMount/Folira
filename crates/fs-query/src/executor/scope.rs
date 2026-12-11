use super::{Cancelled, Generation, Id, Index, Search};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Domain {
    Volume,
    Children(Id),
    Descendants(Id),
    Exact(Id),
}
pub(super) struct Candidates {
    domain: Domain,
    revision: (u64, u64),
    pub ids: Vec<Id>,
}
impl Search {
    pub(super) fn bind(
        &mut self,
        index: &Index,
        domain: Domain,
        generation: &Generation,
        ticket: u64,
    ) -> Result<(), Cancelled> {
        if domain == Domain::Volume {
            if self.candidates.take().is_some() {
                self.previous = None;
            }
            return Ok(());
        }
        if self
            .candidates
            .as_ref()
            .is_some_and(|c| c.domain == domain && c.revision == index.revision())
        {
            return Ok(());
        }
        let (Domain::Exact(root) | Domain::Children(root) | Domain::Descendants(root)) = domain
        else {
            unreachable!()
        };
        if root.0 as usize >= index.slots()
            || !index.live(root)
            || (!matches!(domain, Domain::Exact(_)) && !index.is_dir(root))
        {
            return Err(Cancelled);
        }
        let ids = if matches!(domain, Domain::Exact(_)) {
            vec![root]
        } else if matches!(domain, Domain::Descendants(_))
            && let Some(mut mask) = fs_index::DirectoryMask::for_large_tree(index, root)
        {
            let n = index.slots();
            let t = index.totals(root);
            let mut ids = Vec::with_capacity((t.files + t.dirs) as usize);
            for start in (0..n).step_by(8192) {
                generation.check(ticket)?;
                mask.observe(index, start..n.min(start + 8192));
            }
            for start in (0..n).step_by(8192) {
                generation.check(ticket)?;
                ids.extend(
                    (start..n.min(start + 8192))
                        .map(|i| Id(i as u32))
                        .filter(|&id| mask.contains(index, id)),
                );
            }
            ids
        } else {
            let mut ids = Vec::new();
            let mut dirs = vec![root];
            while let Some(parent) = dirs.pop() {
                for id in index.children(parent) {
                    if ids.len().is_multiple_of(4096) {
                        generation.check(ticket)?;
                    }
                    ids.push(id);
                    if matches!(domain, Domain::Descendants(_)) && index.is_dir(id) {
                        dirs.push(id);
                    }
                }
            }
            ids
        };
        // A move can change membership without changing a descendant's own metadata.
        self.previous = None;
        self.candidates = Some(Candidates {
            domain,
            revision: index.revision(),
            ids,
        });
        Ok(())
    }
}
