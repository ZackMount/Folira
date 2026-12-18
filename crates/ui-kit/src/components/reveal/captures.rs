use egui::{Context, Id, ViewportId};
use rustc_hash::FxHashMap;

// Retained paint includes pinned GPU textures. A virtual list must retain
// only recently rendered rows, even when every row has a different ID.
// Nested immediate viewports share the root pass, so painting a second
// window cannot evict the first window's current frame.
#[derive(Clone, Default)]
struct Captures<T> {
    pass: u64,
    entries: FxHashMap<Id, (u64, T)>,
}

impl<T: Clone + Default + Send + Sync + 'static> Captures<T> {
    fn edit<R>(ctx: &Context, edit: impl FnOnce(&mut Self) -> R) -> R {
        ctx.data_mut(|d| edit(d.get_temp_mut_or_default::<Self>(Id::new("transition-captures"))))
    }
}

pub(super) fn take<T: Clone + Default + Send + Sync + 'static>(ctx: &Context, id: Id) -> T {
    let now = ctx.cumulative_pass_nr_for(ViewportId::ROOT);
    Captures::<T>::edit(ctx, |captures| {
        if captures.pass != now {
            captures.pass = now;
            captures
                .entries
                .retain(|_, (pass, _)| now.saturating_sub(*pass) <= 1);
        }
        let (pass, state) = captures.entries.entry(id).or_default();
        *pass = now;
        std::mem::take(state)
    })
}

pub(super) fn save<T: Clone + Default + Send + Sync + 'static>(ctx: &Context, id: Id, state: T) {
    Captures::<T>::edit(ctx, |captures| {
        captures.entries.insert(id, (captures.pass, state));
    });
}

pub(super) fn clear<T: Clone + Default + Send + Sync + 'static>(ctx: &Context, id: Id) {
    Captures::<T>::edit(ctx, |captures| {
        captures.entries.remove(&id);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn offscreen_rows_release_pinned_resources_across_passes() {
        let ctx = Context::default();
        let texture = Arc::new(());
        for page in 0..128 {
            let frame = ctx.run(egui::RawInput::default(), |ctx| {
                for row in 0..32 {
                    let id = Id::new((page, row));
                    assert!(take::<Option<Arc<()>>>(ctx, id).is_none());
                    save(ctx, id, Some(texture.clone()));
                }
            });
            assert_ne!(frame.viewport_output.len(), 0);
            assert!(Arc::strong_count(&texture) <= 65);
        }
    }
}
