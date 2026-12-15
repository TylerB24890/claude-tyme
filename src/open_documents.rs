use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::Mutex;

use block2::RcBlock;
use eframe::egui;
use objc2::rc::Retained;
use objc2::runtime::NSObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::NSApplicationWillFinishLaunchingNotification;
use objc2_foundation::{
    NSAppleEventDescriptor, NSAppleEventManager, NSNotification, NSNotificationCenter,
    NSObjectProtocol,
};

const CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt");
const OPEN_DOCUMENTS: u32 = u32::from_be_bytes(*b"odoc");
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");

static WAITING: Mutex<Waiting> = Mutex::new(Waiting {
    paths: Vec::new(),
    ctx: None,
});

struct Waiting {
    paths: Vec<PathBuf>,
    ctx: Option<egui::Context>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ClaudeTymeOpenDocuments"]
    struct Handler;

    unsafe impl NSObjectProtocol for Handler {}

    impl Handler {
        #[unsafe(method(handleOpen:reply:))]
        fn handle_open(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            let list: Option<Retained<NSAppleEventDescriptor>> =
                unsafe { msg_send![event, paramDescriptorForKeyword: DIRECT_OBJECT] };
            let Some(list) = list else { return };
            let paths = (1..=list.numberOfItems())
                .filter_map(|index| list.descriptorAtIndex(index)?.fileURLValue()?.to_file_path());
            let mut waiting = WAITING.lock().unwrap();
            waiting.paths.extend(paths);
            if let Some(ctx) = &waiting.ctx {
                ctx.request_repaint();
            }
        }
    }
);

/// Files opened from Finder arrive as an Apple event, which AppKit sends during launch for a cold start.
/// Its own handler only reaches an app delegate, and winit owns that, so ours goes in just before launch ends.
pub fn listen() {
    let install = RcBlock::new(|_: NonNull<NSNotification>| {
        let mtm = MainThreadMarker::new().expect("launch runs on the main thread");
        let handler: Retained<Handler> = unsafe { msg_send![Handler::alloc(mtm), init] };
        unsafe {
            let _: () = msg_send![
                &NSAppleEventManager::sharedAppleEventManager(),
                setEventHandler: &*handler,
                andSelector: sel!(handleOpen:reply:),
                forEventClass: CORE_EVENT_CLASS,
                andEventID: OPEN_DOCUMENTS,
            ];
        }
        std::mem::forget(handler);
    });
    unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSApplicationWillFinishLaunchingNotification),
            None,
            None,
            &install,
        );
    }
}

/// Takes the files opened since the last call, and wakes `ctx` when more arrive.
pub fn take(ctx: &egui::Context) -> Vec<PathBuf> {
    let mut waiting = WAITING.lock().unwrap();
    waiting.ctx.get_or_insert_with(|| ctx.clone());
    std::mem::take(&mut waiting.paths)
}
