//! Native file dialogs that don't block the frame.
//!
//! A blocking dialog (`rfd::FileDialog`) runs its own modal loop inside the
//! frame. On macOS that loop delivers the main window's events (a resize of
//! the dialog is enough) back into winit while it's still handling the frame,
//! and winit panics. So dialogs are async: the app asks for one with
//! [`FileDialogs::request`], [`FileDialogs::start`] opens it at the end of the
//! frame (where the window is at hand, as the dialog's parent), and
//! [`FileDialogs::poll`] hands back the chosen path in a later frame.
//!
//! On macOS the dialog is a sheet on the main window, so it must be created
//! on the main thread; only waiting for it happens on a helper thread.

use std::future::Future;
use std::path::PathBuf;
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::Thread;

use eframe::egui;
use rfd::{AsyncFileDialog, FileHandle};

/// Whether the dialog picks an existing file or a file to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Open,
    Save,
}

struct Request<P> {
    purpose: P,
    dialog: AsyncFileDialog,
    mode: Mode,
}

/// At most one file dialog at a time. `P` says what the chosen path is for.
pub struct FileDialogs<P> {
    request: Option<Request<P>>,
    pending: Option<(P, Receiver<Option<PathBuf>>)>,
}

impl<P> Default for FileDialogs<P> {
    fn default() -> Self {
        Self {
            request: None,
            pending: None,
        }
    }
}

impl<P> FileDialogs<P> {
    /// Whether a dialog is asked for or open: the app takes no shortcuts.
    pub fn is_busy(&self) -> bool {
        self.request.is_some() || self.pending.is_some()
    }

    /// Asks for `dialog`, opened at the end of the frame. Ignored while
    /// another one is asked for or open.
    pub fn request(&mut self, purpose: P, dialog: AsyncFileDialog, mode: Mode) {
        if !self.is_busy() {
            self.request = Some(Request {
                purpose,
                dialog,
                mode,
            });
        }
    }

    /// Opens the requested dialog, if any, over `parent`. Call on the main
    /// thread, outside any UI closure.
    pub fn start(&mut self, ctx: &egui::Context, parent: &eframe::Frame) {
        let Some(Request {
            purpose,
            dialog,
            mode,
        }) = self.request.take()
        else {
            return;
        };
        let dialog = dialog.set_parent(parent);
        // Created here, on the main thread: on macOS this begins the sheet.
        let future: Pin<Box<dyn Future<Output = Option<FileHandle>> + Send>> = match mode {
            Mode::Open => Box::pin(dialog.pick_file()),
            Mode::Save => Box::pin(dialog.save_file()),
        };
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let path = block_on(future).map(|h| h.path().to_path_buf());
            let _ = tx.send(path);
            ctx.request_repaint();
        });
        self.pending = Some((purpose, rx));
    }

    /// The chosen path and what it's for, once the dialog closed with one.
    /// A cancelled dialog yields nothing.
    pub fn poll(&mut self) -> Option<(P, PathBuf)> {
        let (_, rx) = self.pending.as_ref()?;
        let path = match rx.try_recv() {
            Ok(path) => path,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => None,
        };
        let (purpose, _) = self.pending.take()?;
        Some((purpose, path?))
    }
}

/// Runs `future` to completion on this thread.
fn block_on<F: Future>(future: F) -> F::Output {
    struct Unpark(Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(out) => return out,
            Poll::Pending => std::thread::park(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_on_waits_for_a_wake_from_another_thread() {
        let (tx, rx) = channel::<u32>();
        let future = std::future::poll_fn(move |cx| match rx.try_recv() {
            Ok(v) => Poll::Ready(v),
            Err(_) => {
                let waker = cx.waker().clone();
                let tx = tx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(7);
                    waker.wake();
                });
                Poll::Pending
            }
        });
        assert_eq!(block_on(future), 7);
    }
}
