//! Keep one grab for the viewport. The last painted gaps are the only
//! places the user can point at while the layout spring is still moving.
use super::{Axis, Id, Node, Placed, Pos2, Rect, ScalarTrack, Sense, Spring, Ui, paint_divider};
use egui::{CursorIcon, Event, PointerButton};

#[derive(Clone, Copy)]
struct Handle {
    id: Id,
    axis: Axis,
    area: Rect,
}

impl Handle {
    fn hit(self) -> Rect {
        self.area.expand(1.)
    }
}

#[derive(Clone, Copy)]
struct Grab {
    id: Id,
    offset: f32,
    pos: Pos2,
}

#[derive(Clone, Default)]
pub(super) struct Dividers {
    workspace: Option<Id>,
    handles: Vec<Handle>,
    grab: Option<Grab>,
    released: bool,
}

impl Dividers {
    fn state_id(ui: &Ui) -> Id {
        ui.make_persistent_id("split-dividers")
    }

    pub fn begin(ui: &Ui, workspace: Id) -> Self {
        let ctx = ui.ctx();
        let mut state =
            ui.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<Self>(Self::state_id(ui))));
        if state.workspace != Some(workspace) || !ui.is_enabled() || !ui.input(|i| i.focused) {
            return Self {
                workspace: Some(workspace),
                ..Self::default()
            };
        }
        // Process the latest press and only a release that followed it.
        // A mouse-up and a second grab can share a single display interval.
        let (press, release, down, at) = ctx.input(|i| {
            let mut press = None;
            let mut release = None;
            for e in &i.events {
                if let Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    ..
                } = e
                {
                    if *pressed {
                        press = Some(*pos);
                        release = None;
                    } else {
                        release = Some(*pos);
                    }
                }
            }
            (
                press,
                release,
                i.pointer.primary_down(),
                i.pointer.interact_pos(),
            )
        });
        if let Some(pos) = press {
            let claimed = ctx.dragged_id();
            let target = state
                .handles
                .iter()
                .find(|h| {
                    Some(h.id) == claimed
                        && h.hit()
                            .expand(ui.style().interaction.interact_radius)
                            .contains(pos)
                })
                .or_else(|| state.handles.iter().find(|h| h.hit().contains(pos)));
            state.grab = target
                .filter(|_| ctx.layer_id_at(pos) == Some(ui.layer_id()))
                .map(|h| {
                    let dim = usize::from(h.axis == Axis::Down);
                    Grab {
                        id: h.id,
                        offset: pos[dim] - h.area.center()[dim],
                        pos,
                    }
                });
        }
        if !down && release.is_none() {
            state.grab = None;
        }
        state.released = release.is_some();
        if let Some(grab) = &mut state.grab {
            if let Some(pos) = release.or(at) {
                grab.pos = pos;
            }
            if down {
                ctx.set_dragged_id(grab.id);
            }
        }
        state.handles.clear();
        state
    }

    pub fn dragging(&self) -> bool {
        self.grab.is_some()
    }

    pub fn center(&self, id: Id, dim: usize) -> Option<f32> {
        self.grab
            .filter(|g| g.id == id)
            .map(|g| g.pos[dim] - g.offset)
    }

    fn collect<P>(&mut self, node: &Node<P>, id: Id, tiles: &[Placed<P>]) -> Option<Rect> {
        match node {
            Node::Tabs { id, .. } => tiles.iter().find(|t| t.id == *id).map(|t| t.rect),
            Node::Split {
                axis,
                first,
                second,
                ..
            } => {
                let a = self.collect(first, id.with(false), tiles);
                let b = self.collect(second, id.with(true), tiles);
                let (Some(a), Some(b)) = (a, b) else {
                    return a.or(b);
                };
                let mut area = a.union(b);
                let dim = usize::from(*axis == Axis::Down);
                area.min[dim] = a.max[dim];
                area.max[dim] = b.min[dim];
                if area.is_positive() {
                    self.handles.push(Handle {
                        id,
                        axis: *axis,
                        area,
                    });
                }
                Some(a.union(b))
            }
        }
    }

    pub fn finish<P>(
        mut self,
        ui: &mut Ui,
        workspace: Id,
        root: Option<&Node<P>>,
        tiles: &[Placed<P>],
    ) {
        if let Some(root) = root
            && tiles.len() > 1
        {
            self.collect(root, workspace, tiles);
        }
        let mut held = false;
        for &h in &self.handles {
            let res = ui.interact(h.hit(), h.id, Sense::drag());
            let dragging = self.grab.is_some_and(|g| g.id == h.id);
            held |= dragging;
            let active = dragging || (self.grab.is_none() && res.hovered());
            if active {
                ui.ctx().set_cursor_icon(if h.axis == Axis::Across {
                    CursorIcon::ResizeHorizontal
                } else {
                    CursorIcon::ResizeVertical
                });
            }
            let hot = ScalarTrack::spring_from(
                ui.ctx(),
                h.id.with("divider-hot"),
                0.,
                f32::from(active),
                Spring::Scroll,
            )
            .clamp(0., 1.);
            let drag = ScalarTrack::spring_from(
                ui.ctx(),
                h.id.with("divider-drag"),
                0.,
                f32::from(dragging),
                Spring::Snappy,
            )
            .clamp(0., 1.);
            paint_divider(ui, h.area, h.axis, hot, drag);
        }
        if self.released || !held {
            self.grab = None;
        }
        ui.data_mut(|d| d.insert_temp(Self::state_id(ui), self));
    }
}
