use super::Event;
use crate::macos::pasteboard::file_pasteboard_item;
use egui::{Context, Rect, pos2};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{
    NSCursor, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession,
    NSDraggingSource, NSEvent, NSPasteboardWriting, NSView, NSWorkspace,
};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    Back,
    Step(usize),
    Proxy,
}

#[derive(Default)]
pub(super) struct Regions {
    pub buttons: Vec<(Rect, Target)>,
    pub path: Option<PathBuf>,
}

pub(super) struct InputState {
    ctx: Context,
    regions: RefCell<Regions>,
    down: Cell<Option<Target>>,
    ready: Cell<bool>,
    dragging: Cell<bool>,
    event: Cell<Option<Event>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind=MainThreadOnly]
    #[name="FoliraCompanionInput"]
    #[ivars=InputState]
    pub(super) struct Input;

    unsafe impl NSObjectProtocol for Input {}

    impl Input {
        #[unsafe(method(acceptsFirstMouse:))]
        fn accept_first_mouse(&self,_event:Option<&NSEvent>)->bool {true}

        #[unsafe(method(mouseDown:))]
        fn press(&self,event:&NSEvent) {
            if !self.ivars().ready.get(){return;}
            let target=self.target(event);
            self.ivars().down.set(target);
            if target.is_none() && let Some(window)=self.window(){
                window.performWindowDragWithEvent(event);
            }
        }

        #[unsafe(method(mouseUp:))]
        fn release(&self,event:&NSEvent) {
            let Some(start)=self.ivars().down.take() else{return;};
            if self.target(event)!=Some(start){return;}
            match start{
                Target::Back=>self.send(Event::Back),
                Target::Step(n)=>self.send(Event::Step(n)),
                Target::Proxy=>self.send(Event::Reveal),
            }
        }

        #[unsafe(method(resetCursorRects))]
        fn reset_cursors(&self) {
            let h=self.bounds().size.height;
            for (r,what) in &self.ivars().regions.borrow().buttons{
                let cursor=if *what==Target::Proxy{NSCursor::openHandCursor()}else{NSCursor::pointingHandCursor()};
                self.addCursorRect_cursor(super::geometry::native(h as f32,*r),&cursor);
            }
        }

        #[unsafe(method(mouseDragged:))]
        fn drag(&self,event:&NSEvent){
            if self.ivars().down.get()!=Some(Target::Proxy){return;}
            self.ivars().down.set(None);
            let Some(path)=self.ivars().regions.borrow().path.clone() else{return;};
            let Some(item)=file_pasteboard_item(&path) else {self.send(Event::Reveal);return;};
            let writer:&ProtocolObject<dyn NSPasteboardWriting>=ProtocolObject::from_ref(&*item);
            let icon=NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(&path.to_string_lossy()));
            let loc=self.convertPoint_fromView(event.locationInWindow(),None);
            let tile=NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(),writer);
            let rect=NSRect::new(NSPoint::new(loc.x-16.,loc.y-16.),NSSize::new(32.,32.));
            // SAFETY: A retained NSImage is a supported NSDraggingItem image component.
            unsafe{tile.setDraggingFrame_contents(rect,Some(icon.as_ref()));}
            let source:&ProtocolObject<dyn NSDraggingSource>=ProtocolObject::from_ref(self);
            self.ivars().dragging.set(true);
            self.ivars().ctx.request_repaint_of(egui::ViewportId::ROOT);
            self.beginDraggingSessionWithItems_event_source(&NSArray::from_retained_slice(&[tile]),event,source);
        }
    }

    unsafe impl NSDraggingSource for Input{
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn mask(&self,_session:&NSDraggingSession,context:NSDraggingContext)->NSDragOperation{
            if context==NSDraggingContext::WithinApplication{ NSDragOperation::None }
            else{NSDragOperation::Copy|NSDragOperation::Link|NSDragOperation::Generic}
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn ended(&self,_session:&NSDraggingSession,_point:NSPoint,operation:NSDragOperation){
            self.ivars().dragging.set(false);
            self.send(Event::Drop(operation!=NSDragOperation::None));
        }
    }
);

impl Input {
    pub fn new(mtm: MainThreadMarker, ctx: &Context) -> Retained<Self> {
        let obj = Self::alloc(mtm).set_ivars(InputState {
            ctx: ctx.clone(),
            regions: RefCell::default(),
            down: Cell::default(),
            ready: Cell::new(false),
            dragging: Cell::default(),
            event: Cell::default(),
        });
        // SAFETY: This subclass's Rust ivars are initialized before NSView's designated initializer.
        unsafe { msg_send![super(obj),initWithFrame:NSRect::default()] }
    }

    pub fn update(&self, regions: Regions) -> Regions {
        let previous = self.ivars().regions.replace(regions);
        self.ivars().down.set(None);
        if let Some(w) = self.window() {
            w.invalidateCursorRectsForView(self);
        }
        previous
    }

    pub fn set_ready(&self, ready: bool) {
        self.ivars().ready.set(ready);
        if !ready {
            self.ivars().down.set(None);
        }
    }
    pub fn dragging(&self) -> bool {
        self.ivars().dragging.get()
    }
    pub fn take(&self) -> Option<Event> {
        self.ivars().event.take()
    }

    fn send(&self, event: Event) {
        self.ivars().event.set(Some(event));
        self.ivars().ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
    fn target(&self, event: &NSEvent) -> Option<Target> {
        let p = self.convertPoint_fromView(event.locationInWindow(), None);
        let pt = pos2(p.x as f32, (self.bounds().size.height - p.y) as f32);
        self.ivars()
            .regions
            .borrow()
            .buttons
            .iter()
            .rev()
            .find_map(|(rect, target)| rect.contains(pt).then_some(*target))
    }
}
