use std::ffi::c_void;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSView, NSViewFrameDidChangeNotification, NSWindow, NSWindowButton, NSWindowStyleMask,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSOperationQueue};

const BUTTON_SIZE: f64 = 14.0;
const LEFT_MARGIN: f64 = 12.0;
const BUTTON_SPACING: f64 = 6.0;

/// macOS keeps its window buttons in its own title bar, about 28pt tall. Growing that bar to ours and pinning the
/// buttons to its centre with Auto Layout centres them in ours; AppKit then keeps them there through resizes
/// without a frame of flicker. macOS resets the bar's height on some layouts, so a frame-change observer puts it back.
/// `ns_view` is the content view from the window's AppKit handle, used on the main thread.
pub fn center_in_title_bar(ns_view: NonNull<c_void>, height: f64) {
    let view = unsafe { ns_view.cast::<NSView>().as_ref() };
    let Some(window) = view.window() else {
        return;
    };
    let Some(bar) = window
        .standardWindowButton(NSWindowButton::CloseButton)
        .and_then(|close| unsafe { close.superview() })
    else {
        return;
    };
    let Some(container) = (unsafe { bar.superview() }) else {
        return;
    };
    set_height(&window, &container, height);
    bar.setTranslatesAutoresizingMaskIntoConstraints(false);
    bar.heightAnchor()
        .constraintEqualToConstant(height)
        .setActive(true);
    bar.topAnchor()
        .constraintEqualToAnchor(&container.topAnchor())
        .setActive(true);
    bar.leadingAnchor()
        .constraintEqualToAnchor(&container.leadingAnchor())
        .setActive(true);
    bar.trailingAnchor()
        .constraintEqualToAnchor(&container.trailingAnchor())
        .setActive(true);
    let kinds = [
        NSWindowButton::CloseButton,
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ];
    for (index, kind) in kinds.into_iter().enumerate() {
        let Some(button) = window.standardWindowButton(kind) else {
            continue;
        };
        button.setTranslatesAutoresizingMaskIntoConstraints(false);
        button
            .widthAnchor()
            .constraintEqualToConstant(BUTTON_SIZE)
            .setActive(true);
        button
            .heightAnchor()
            .constraintEqualToConstant(BUTTON_SIZE)
            .setActive(true);
        let left = LEFT_MARGIN + index as f64 * (BUTTON_SIZE + BUTTON_SPACING);
        button
            .leadingAnchor()
            .constraintEqualToAnchor_constant(&bar.leadingAnchor(), left)
            .setActive(true);
        button
            .centerYAnchor()
            .constraintEqualToAnchor(&bar.centerYAnchor())
            .setActive(true);
    }

    container.setPostsFrameChangedNotifications(true);
    let watched = container.clone();
    let restore = RcBlock::new(move |_: NonNull<NSNotification>| {
        if !window.styleMask().contains(NSWindowStyleMask::FullScreen) {
            set_height(&window, &watched, height);
        }
    });
    unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSViewFrameDidChangeNotification),
            Some(&container),
            Some(&NSOperationQueue::mainQueue()),
            &restore,
        );
    }
}

/// Only writes a changed frame, since writing posts the frame-change notice that calls this again.
fn set_height(window: &Retained<NSWindow>, container: &NSView, height: f64) {
    let mut frame = container.frame();
    let top = window.frame().size.height - height;
    if frame.size.height == height && frame.origin.y == top {
        return;
    }
    frame.size.height = height;
    frame.origin.y = top;
    container.setFrame(frame);
}
