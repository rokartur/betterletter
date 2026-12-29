//! The system's reduced motion setting.

use gpui_kit::App;

/// Sets the app's reduced motion from the system's now and on each change of it; kit spinners, shimmers and
/// transitions then rest on one frame.
pub fn follow_reduced_motion(cx: &mut App) {
    cx.set_reduce_motion(system_reduces_motion());
    #[cfg(all(target_os = "macos", not(test)))]
    {
        let (changed, changes) = async_channel::unbounded();
        observe_display_options(changed);
        cx.spawn(async move |cx| {
            while changes.recv().await.is_ok() {
                cx.update(|cx| cx.set_reduce_motion(system_reduces_motion()));
            }
        })
        .detach();
    }
    #[cfg(all(target_os = "linux", not(test)))]
    if !system_reduces_motion() {
        use ashpd::desktop::settings::{ReducedMotion, Settings};
        use futures_lite::StreamExt as _;
        cx.spawn(async move |cx| {
            let Ok(settings) = Settings::new().await else { return };
            let changes = settings.receive_reduced_motion_changed().await;
            if let Ok(motion) = settings.reduced_motion().await {
                cx.update(|cx| cx.set_reduce_motion(motion == ReducedMotion::ReducedMotion));
            }
            let Ok(changes) = changes else { return };
            let mut changes = std::pin::pin!(changes);
            while let Some(motion) = changes.next().await {
                cx.update(|cx| cx.set_reduce_motion(motion == ReducedMotion::ReducedMotion));
            }
        })
        .detach();
    }
}

/// Tests look at what is there in the end, not at how it comes.
#[cfg(test)]
fn system_reduces_motion() -> bool {
    true
}

#[cfg(all(target_os = "macos", not(test)))]
fn system_reduces_motion() -> bool {
    #[cfg(feature = "driver")]
    if std::env::var_os("BETTERLETTER_STILL").is_some() {
        return true;
    }
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

#[cfg(not(any(test, target_os = "macos")))]
fn system_reduces_motion() -> bool {
    cfg!(feature = "driver") && std::env::var_os("BETTERLETTER_STILL").is_some()
}

/// Sends `()` on each change of the accessibility display options, reduced motion among them.
#[cfg(all(target_os = "macos", not(test)))]
fn observe_display_options(changed: async_channel::Sender<()>) {
    use objc2_app_kit::{NSWorkspace, NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification};
    let block = block2::RcBlock::new(move |_: std::ptr::NonNull<objc2_foundation::NSNotification>| {
        let _ = changed.try_send(());
    });
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    // The block only sends on a channel, so it is sound on whatever thread the center calls it.
    let observer = unsafe { center.addObserverForName_object_queue_usingBlock(Some(NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification), None, None, &block) };
    // Observed for the app's whole life, so the registration is never removed.
    std::mem::forget(observer);
}
