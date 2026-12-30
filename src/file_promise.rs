//! AppKit file promises cover files and directories that do not exist locally. Finder
//! supplies the actual destination after the drop, possibly with a new name.
//! Only the promised filename and type are advertised, never SSH credentials.
use std::path::PathBuf;
use tokio::sync::oneshot;

pub struct Destination {
    pub local: PathBuf,
    completion: Completion,
}

// Every accepted promise must be resolved exactly once, even if the tab
// is closed, the worker fails or the owning UI task is dropped.
struct Completion(Option<Box<dyn FnOnce(bool)>>);

impl Drop for Completion {
    fn drop(&mut self) {
        if let Some(done) = self.0.take() {
            done(false);
        }
    }
}

impl Destination {
    pub(super) fn new(local: PathBuf, done: impl FnOnce(bool) + 'static) -> Self {
        Self {
            local,
            completion: Completion(Some(Box::new(done))),
        }
    }

    pub fn finish(mut self, ok: bool) {
        if let Some(done) = self.completion.0.take() {
            done(ok);
        }
    }
}

pub type Offer = oneshot::Sender<Destination>;

#[cfg(target_os = "macos")]
pub use mac::{begin, remember_press};

#[cfg(not(target_os = "macos"))]
pub fn remember_press(_: &gpui::Window) {}

#[cfg(not(target_os = "macos"))]
pub fn begin(_: &gpui::Window, _: &str, _: bool, _: Offer) -> bool {
    false
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use crate::native_view;
    use block2::DynBlock;
    use objc2::{
        AnyThread, DefinedClass, MainThreadOnly, Message, define_class, msg_send,
        rc::Retained,
        runtime::{AnyObject, ProtocolObject},
    };
    use objc2_app_kit::{
        NSDraggingItem, NSEvent, NSEventType, NSFilePromiseProvider, NSFilePromiseProviderDelegate,
        NSWorkspace,
    };
    use objc2_foundation::{
        MainThreadMarker, NSArray, NSError, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize,
        NSString, NSURL, ns_string,
    };
    use objc2_uniform_type_identifiers::{UTType, UTTypeData, UTTypeFolder};
    use std::{cell::Cell, path::Path, ptr};

    struct Ivars {
        name: Retained<NSString>,
        is_dir: bool,
        offer: Cell<Option<Offer>>,
    }

    define_class!(
        // SAFETY: NSObject has no additional subclassing requirements.
        // The provider uses AppKit's default main operation queue. Only the
        // GPUI foreground task owns the copied Objective-C completion block.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[ivars = Ivars]
        struct TideTTYFilePromiseDelegate;

        unsafe impl NSObjectProtocol for TideTTYFilePromiseDelegate {}

        unsafe impl NSFilePromiseProviderDelegate for TideTTYFilePromiseDelegate {
            #[unsafe(method_id(filePromiseProvider:fileNameForType:))]
            fn promised_name(&self, _: &NSFilePromiseProvider, _: &NSString) -> Retained<NSString> {
                self.ivars().name.clone()
            }

            #[unsafe(method(filePromiseProvider:writePromiseToURL:completionHandler:))]
            fn write(
                &self,
                _: &NSFilePromiseProvider,
                url: &NSURL,
                block: &DynBlock<dyn Fn(*mut NSError)>,
            ) {
                if MainThreadMarker::new().is_none() {
                    failed(block);
                    return;
                }
                let Some(offer) = self.ivars().offer.take() else {
                    failed(block);
                    return;
                };
                deliver(offer, url, self.ivars().is_dir, block);
            }
        }
    );

    fn destination(url: &NSURL, is_dir: bool) -> Option<PathBuf> {
        if !url.isFileURL() || (!is_dir && url.hasDirectoryPath()) {
            return None;
        }
        // Finder may rename the item, and a directory URL can end in '/'.
        // Preserve its chosen basename but strip the slash for atomic rename.
        let path = url.to_file_path()?;
        if !path.is_absolute() {
            return None;
        }
        Some(path.parent()?.join(path.file_name()?))
    }

    fn deliver(offer: Offer, url: &NSURL, is_dir: bool, block: &DynBlock<dyn Fn(*mut NSError)>) {
        let Some(local) = destination(url, is_dir) else {
            failed(block);
            return;
        };
        // Keep the original URL, including any temporary access grant, alive
        // until the asynchronous operation has completed on this same thread.
        let destination_url = url.retain();
        let block = block.copy();
        // The completion may outlive this delegate. If the user closed
        // the tab, dropping the undeliverable value reports failure.
        let _ = offer.send(Destination::new(local, move |ok| {
            if ok {
                block.call((ptr::null_mut(),));
            } else {
                failed(&block);
            }
            drop(destination_url);
        }));
    }

    fn failed(block: &DynBlock<dyn Fn(*mut NSError)>) {
        let error = NSError::new(1, ns_string!("dev.tidetty.TideTTY.SFTP"));
        block.call((Retained::as_ptr(&error).cast_mut(),));
    }

    fn provider(
        mtm: MainThreadMarker,
        name: &str,
        is_dir: bool,
        kind: &UTType,
        offer: Offer,
    ) -> Retained<NSFilePromiseProvider> {
        let delegate = TideTTYFilePromiseDelegate::alloc(mtm).set_ivars(Ivars {
            name: NSString::from_str(name),
            is_dir,
            offer: Cell::new(Some(offer)),
        });
        // SAFETY: NSObject's designated initializer.
        let delegate: Retained<TideTTYFilePromiseDelegate> =
            unsafe { msg_send![super(delegate), init] };
        let provider = NSFilePromiseProvider::initWithFileType_delegate(
            NSFilePromiseProvider::alloc(),
            &kind.identifier(),
            ProtocolObject::from_ref(&*delegate),
        );
        // SAFETY: delegate is weak. userInfo retains it exactly as long as
        // AppKit owns the promise; the delegate holds no reference back.
        unsafe { provider.setUserInfo(Some(&delegate)) };
        provider
    }

    thread_local! {
        // One physical left button can initiate only one gesture at a time.
        // GPUI can cross the drag threshold on a synthetic mouse move, when
        // currentEvent has already changed. Keep the original press like GPUI's
        // macOS file URL transport, but supply a file promise instead of a URL.
        static PRESS: Cell<Option<Retained<NSEvent>>> = const { Cell::new(None) };
    }

    pub fn remember_press(window: &gpui::Window) {
        let event = MainThreadMarker::new()
            .and_then(|mtm| native_view(window, mtm))
            .and_then(|view| view.window())
            .and_then(|source| {
                source.currentEvent().filter(|event| {
                    event.r#type() == NSEventType::LeftMouseDown
                        && event.windowNumber() == source.windowNumber()
                })
            });
        PRESS.set(event);
    }

    fn content_type(name: &str, is_dir: bool) -> Retained<UTType> {
        // SAFETY: both UTTypes are process-lifetime system constants.
        if is_dir {
            return unsafe { UTTypeFolder }.retain();
        }
        let data = unsafe { UTTypeData };
        Path::new(name)
            .extension()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .and_then(|ext| {
                UTType::typeWithFilenameExtension_conformingToType(&NSString::from_str(ext), data)
            })
            .filter(|kind| !kind.isDynamic())
            .unwrap_or_else(|| data.retain())
    }

    pub fn begin(window: &gpui::Window, name: &str, is_dir: bool, offer: Offer) -> bool {
        let Some(mtm) = MainThreadMarker::new() else {
            return false;
        };
        let Some(view) = native_view(window, mtm) else {
            return false;
        };
        let Some(source) = view.window() else {
            return false;
        };
        let event = PRESS
            .take()
            .filter(|e| {
                e.windowNumber() == source.windowNumber() && NSEvent::pressedMouseButtons() & 1 != 0
            })
            .or_else(|| {
                source.currentEvent().filter(|e| {
                    e.windowNumber() == source.windowNumber()
                        && matches!(
                            e.r#type(),
                            NSEventType::LeftMouseDragged | NSEventType::LeftMouseDown
                        )
                })
            });
        let Some(event) = event else { return false };
        let kind = content_type(name, is_dir);
        let promise = provider(mtm, name, is_dir, &kind, offer);
        let item = NSDraggingItem::initWithPasteboardWriter(
            NSDraggingItem::alloc(),
            ProtocolObject::from_ref(&*promise),
        );
        let icon = NSWorkspace::sharedWorkspace().iconForContentType(&kind);
        let p = view.convertPoint_fromView(event.locationInWindow(), None);
        let frame = NSRect::new(NSPoint::new(p.x - 16., p.y - 16.), NSSize::new(32., 32.));
        // SAFETY: the image is an NSImage. GPUI 0.3 registers its NSWindow
        // as an NSDraggingSource, offering Copy outside the app and clearing
        // its own mouse tracking when the AppKit session ends.
        unsafe {
            item.setDraggingFrame_contents(frame, Some(&icon));
            let items = NSArray::from_slice(&[&*item]);
            let session: *mut AnyObject = msg_send![&*view,
                beginDraggingSessionWithItems: &*items, event: &*event, source: &*source
            ];
            !session.is_null()
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use block2::RcBlock;
        use std::{cell::RefCell, rc::Rc};

        #[test]
        fn appkit_can_resolve_both_file_promise_delegate_callbacks() {
            use objc2::{ClassType, ProtocolType, sel};
            let class = TideTTYFilePromiseDelegate::class();
            // Some AppKit versions export the selectors without exposing
            // this protocol through objc_getProtocol at test process startup.
            if let Some(protocol) = <dyn NSFilePromiseProviderDelegate>::protocol() {
                assert!(class.conforms_to(protocol));
            }
            assert!(class.responds_to(sel!(filePromiseProvider:fileNameForType:)));
            assert!(
                class.responds_to(sel!(filePromiseProvider:writePromiseToURL:completionHandler:))
            );
        }

        #[test]
        fn promise_type_depends_on_sftp_kind_not_just_extension() {
            assert_eq!(
                content_type("data.txt", true).identifier().to_string(),
                "public.folder"
            );
            assert_eq!(
                content_type("sample", false).identifier().to_string(),
                "public.data"
            );
            assert_ne!(
                content_type("data.txt", false).identifier().to_string(),
                "public.folder"
            );
        }

        #[test]
        fn finder_renamed_folder_works_with_and_without_trailing_slash() {
            let path = Path::new("/tmp/项目 2");
            let folder = NSURL::from_directory_path(path).unwrap();
            let plain = NSURL::from_file_path(path).unwrap();
            for url in [&*folder, &*plain] {
                assert_eq!(
                    destination(url, true).unwrap().as_os_str(),
                    path.as_os_str()
                );
            }
            assert!(destination(&folder, false).is_none());
            assert!(destination(&NSURL::from_directory_path("/").unwrap(), true).is_none());
        }

        #[test]
        fn copied_completion_runs_once_after_publish_or_abandonment() {
            for outcome in [Some(true), Some(false), None] {
                let results = Rc::new(RefCell::new(Vec::new()));
                let captured = results.clone();
                let done = RcBlock::new(move |error: *mut NSError| {
                    captured.borrow_mut().push(error.is_null());
                });
                let (offer, mut receiver) = oneshot::channel();
                let url = NSURL::from_file_path("/tmp/sample 2.txt").unwrap();
                deliver(offer, &url, false, &done);
                drop(done);
                let target = receiver.try_recv().unwrap();
                assert!(results.borrow().is_empty());
                assert_eq!(target.local, Path::new("/tmp/sample 2.txt"));
                match outcome {
                    Some(ok) => target.finish(ok),
                    None => drop(target),
                }
                assert_eq!(*results.borrow(), vec![outcome.unwrap_or(false)]);
            }
        }
    }
}
