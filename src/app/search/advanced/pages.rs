use super::{Command, Destination, Editor, LibraryWindow, Locations, Request, Strings, Window};
use crate::{
    browser::Model,
    unified::{Edit, Library},
};
use egui::{Context, Id, Ui};
use ui_kit::components as c;

pub(super) struct Saving {
    original: Editor,
    pub form: LibraryWindow,
}

pub(in crate::app::search) enum Action {
    Execute(Command),
    Save(Edit),
    Visual(Request),
    Back,
}

fn page_id() -> Id {
    Id::new("advanced-search-pages")
}

impl Window {
    pub(super) fn suspend(&mut self, form: LibraryWindow) {
        let original = self.editor.take().expect("active advanced search");
        self.saving = Some(Box::new(Saving { original, form }));
    }
    pub(super) fn resume(&mut self) {
        let mut draft = self.saving.take().expect("save page").original;
        self.session = self.session.wrapping_add(1);
        draft.snap_layout = true;
        self.editor = Some(draft);
    }
    pub(super) fn finish_close(&mut self, ctx: &Context) {
        self.editor = None;
        self.saving = None;
        c::clear_transition(ctx, page_id());
    }
    pub(super) fn height(&self, ctx: &Context) -> f32 {
        let main = self
            .saving
            .as_ref()
            .map_or(0., |save| save.original.target_height(ctx));
        self.editor
            .as_ref()
            .map_or(main, |e| main.max(e.target_height(ctx)))
    }

    pub(super) fn page(
        &mut self,
        ui: &mut Ui,
        s: &Strings,
        locations: &Locations,
        stale: bool,
        library: &Library,
        model: &Model,
    ) -> Option<Action> {
        let page = match (&self.saving, &self.editor) {
            (Some(_), Some(_)) => 2,
            (Some(_), None) => 1,
            (None, Some(_)) => 0,
            (None, None) => return None,
        };
        let area = ui.available_rect_before_wrap();
        c::animated_page_switch(ui, page_id(), page, c::PageAxis::Horizontal, area, |ui| {
            if let Some(editor) = &mut self.editor {
                let command = ui
                    .push_id((super::WINDOW, self.session), |ui| {
                        editor.show(ui, s, locations, stale)
                    })
                    .inner?;
                if command == Command::Close && self.saving.is_some() {
                    Some(Action::Back)
                } else {
                    Some(Action::Execute(command))
                }
            } else {
                let save = self.saving.as_mut().expect("save editor");
                ui.push_id(("name", self.session), |ui| {
                    save.form.save_page(ui, library, model, s)
                })
                .inner
            }
        })
    }

    pub(super) fn library_owner<'a>(&'a self, library: &'a LibraryWindow) -> &'a LibraryWindow {
        self.saving.as_ref().map_or(library, |save| &save.form)
    }

    pub(super) fn returning_to_library(&self) -> bool {
        self.saving.is_none()
            && self
                .editor
                .as_ref()
                .is_some_and(|editor| matches!(editor.dest, Destination::Library(_)))
    }
}
