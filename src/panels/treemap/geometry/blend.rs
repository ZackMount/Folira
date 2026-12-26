use egui::Ui;
use ui_kit::motion::{DurationPreset, Easing, ScalarTrack};

#[derive(Clone, Copy, Debug)]
pub(in crate::panels::treemap) struct ExtBlend {
    from: Option<u32>,
    to: Option<u32>,
    from_blend: Option<(Option<u32>, f32)>,
    seq: u64,
    t: f32,
}

impl ExtBlend {
    pub(in crate::panels::treemap) fn settled(extension: Option<u32>) -> Self {
        Self {
            from: extension,
            to: extension,
            from_blend: None,
            seq: 0,
            t: 1.0,
        }
    }

    fn raw_mute(selected: Option<u32>, block_ext: Option<u32>) -> f32 {
        match (selected, block_ext) {
            (None, _) => 0.0,
            (Some(_), None) => 1.0,
            (Some(sel), Some(ext)) => f32::from(sel != ext),
        }
    }

    pub(in crate::panels::treemap) fn mute_for(self, block_ext: Option<u32>) -> f32 {
        let end = Self::raw_mute(self.to, block_ext);
        if self.t >= 0.999 {
            return end;
        }
        let start = match self.from_blend {
            Some((prev_from, prev_t)) => {
                let a = Self::raw_mute(prev_from, block_ext);
                let b = Self::raw_mute(self.from, block_ext);
                a + (b - a) * prev_t
            }
            None => Self::raw_mute(self.from, block_ext),
        };
        start + (end - start) * self.t
    }

    pub(in crate::panels::treemap) fn is_animating(self) -> bool {
        self.t < 0.999
    }

    pub(in crate::panels::treemap) fn step(
        ui: &Ui,
        dictionary: (u64, u64),
        target: Option<u32>,
        animate: bool,
    ) -> Self {
        let state_id = ui.id().with("map-ext-blend");
        let anim_base = ui.id().with("map-ext-blend-anim");
        // A slot may have a new spelling between two frames. Its previous
        // highlight must never cross-fade onto an unrelated file.
        let previous = ui
            .ctx()
            .data(|d| d.get_temp::<((u64, u64), Self)>(state_id));
        let prev = previous.and_then(|(epoch, blend)| {
            if epoch == dictionary {
                Some(blend)
            } else {
                ScalarTrack::forget(ui.ctx(), anim_base.with(blend.seq));
                None
            }
        });
        let mut next = match prev {
            None => Self::settled(target),
            Some(mut cur) if !animate => {
                cur.from = target;
                cur.to = target;
                cur.from_blend = None;
                cur.t = 1.0;
                cur
            }
            Some(mut cur) if cur.to != target => {
                ScalarTrack::forget(ui.ctx(), anim_base.with(cur.seq));
                cur.seq = cur.seq.wrapping_add(1);
                cur.from_blend = (cur.t < 0.999).then_some((cur.from, cur.t));
                cur.from = cur.to;
                cur.to = target;
                cur.t = 0.0;
                cur
            }
            Some(cur) => cur,
        };
        if next.t < 0.999 {
            next.t = ScalarTrack::sample_from(
                ui.ctx(),
                anim_base.with(next.seq),
                0.0,
                1.0,
                DurationPreset::Normal,
                Easing::EaseOutCubic,
            )
            .clamp(0.0, 1.0);
            if next.t >= 0.999 {
                next.from = next.to;
                next.from_blend = None;
                next.t = 1.0;
            }
        }
        ui.ctx()
            .data_mut(|d| d.insert_temp(state_id, (dictionary, next)));
        next
    }
}
