mod assets;
mod conflict;
mod notice;
mod progress;
mod shutdown;
mod theme;
#[cfg(not(mcopy_store))]
mod update_prompt;
mod widgets;

use gpui::{
    AppContext, AsyncApp, Bounds, Pixels, Render, Size, WindowHandle,
    WindowOptions,
};
pub use notice::{
    show_notice_window, show_recovery, show_recovery_with_settings,
};
pub use progress::{CopyProgress, show_progress_window};
#[cfg(not(mcopy_store))]
pub use update_prompt::show_update_prompt;

fn run_app(
    launch: impl AsyncFnOnce(&mut AsyncApp) -> anyhow::Result<()> + 'static,
) {
    gpui_platform::application().run(move |cx| {
        assets::register_fonts(cx);
        shutdown::quit_when_last_window_closes(cx);
        cx.spawn(async move |cx| {
            if let Err(error) = launch(cx).await {
                crate::log_error!("could not open the window: {error}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
}

async fn open_window<V: Render + 'static>(
    cx: &AsyncApp,
    size: Size<Pixels>,
    options: fn(Bounds<Pixels>) -> WindowOptions,
    view: V,
) -> anyhow::Result<WindowHandle<V>> {
    let bounds = cx.update(|cx| Bounds::centered(None, size, cx));
    let handle = cx
        .open_window(options(bounds), move |_, cx| cx.new(|_| view))
        .await?;
    cx.update(|cx| cx.activate(true));
    Ok(handle)
}
