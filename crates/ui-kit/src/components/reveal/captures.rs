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
        let owner = ctx.viewport_id();
        ctx.data_mut(|d| edit(d.get_temp_mut_or_default::<Self>(map_id(owner))))
    }
}

fn map_id(owner: ViewportId) -> Id {
    Id::new(("transition-captures", owner))
}

pub(super) fn release<T: Clone + Default + Send + Sync + 'static>(
    ctx: &Context,
    owner: ViewportId,
) {
    ctx.data_mut(|d| d.remove::<Captures<T>>(map_id(owner)));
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
    fn same_widget_id_in_two_windows_is_isolated_and_close_releases_only_its_paint() {
        let ctx = Context::default();
        let other = ViewportId::from_hash_of("second");
        let id = Id::new("same-body");
        let first = Arc::new(1);
        let second = Arc::new(2);
        let raw = |viewport_id| {
            let mut raw = egui::RawInput {
                viewport_id,
                ..egui::RawInput::default()
            };
            raw.viewports.insert(other, egui::ViewportInfo::default());
            raw
        };
        drop(ctx.run(raw(ViewportId::ROOT), |ctx| {
            save(ctx, id, Some(first.clone()));
        }));
        drop(ctx.run(raw(other), |ctx| {
            assert!(take::<Option<Arc<i32>>>(ctx, id).is_none());
            save(ctx, id, Some(second.clone()));
        }));
        release::<Option<Arc<i32>>>(&ctx, other);
        assert_eq!(Arc::strong_count(&second), 1);
        assert_eq!(Arc::strong_count(&first), 2);
        drop(ctx.run(raw(ViewportId::ROOT), |ctx| {
            assert_eq!(take::<Option<Arc<i32>>>(ctx, id).as_deref(), Some(&1));
        }));
        assert_eq!(Arc::strong_count(&first), 1);
    }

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
