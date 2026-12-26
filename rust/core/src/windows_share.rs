//! The native Windows Share dialog for a desktop (HWND) window.
use std::{
    cell::RefCell,
    ffi::{CStr, c_char, c_void},
    thread,
};
use windows::{
    ApplicationModel::DataTransfer::{DataRequestedEventArgs, DataTransferManager},
    Foundation::TypedEventHandler,
    Storage::{IStorageItem, StorageFile},
    Win32::{
        Foundation::HWND,
        System::WinRT::{
            RO_INIT_MULTITHREADED, RO_INIT_SINGLETHREADED, RO_INIT_TYPE, RoInitialize,
            RoUninitialize,
        },
        UI::Shell::IDataTransferManagerInterop,
    },
    core::{HSTRING, Interface, Result, factory},
};
use windows_collections::IIterable;

struct Apartment;
impl Apartment {
    fn init(kind: RO_INIT_TYPE) -> Result<Self> {
        unsafe { RoInitialize(kind)? };
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

struct Handler(DataTransferManager, i64);
impl Drop for Handler {
    fn drop(&mut self) {
        let _ = self.0.RemoveDataRequested(self.1);
    }
}

thread_local! {
    // Register on the UI thread. Replace the previous handler so it can't resend an old payload.
    static HANDLER: RefCell<Option<Handler>> = const { RefCell::new(None) };
    static APARTMENT: Result<Apartment> = Apartment::init(RO_INIT_SINGLETHREADED);
}

/// Called by JNA on the event dispatch thread. The window handle and UTF-8 string are valid for
/// the call. The handler owns its copy of the data until Windows asks for it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn estuary_windows_share(
    window: *mut c_void,
    value: *const c_char,
    is_file: i32,
) -> i32 {
    if window.is_null() || value.is_null() {
        return 0;
    }
    let Ok(value) = (unsafe { CStr::from_ptr(value) }).to_str() else {
        return 0;
    };
    i32::from(show(HWND(window), HSTRING::from(value), is_file != 0).is_ok())
}

fn show(window: HWND, value: HSTRING, is_file: bool) -> Result<()> {
    APARTMENT.with(|init| init.as_ref().map(|_| ()).map_err(Clone::clone))?;
    HANDLER.with(|handler| handler.borrow_mut().take());
    let interop = factory::<DataTransferManager, IDataTransferManagerInterop>()?;
    let manager: DataTransferManager = unsafe { interop.GetForWindow(window)? };
    let handler =
        TypedEventHandler::<DataTransferManager, DataRequestedEventArgs>::new(move |_, args| {
            let request = args.ok()?.Request()?;
            let package = request.Data()?;
            package.Properties()?.SetTitle(&HSTRING::from("Estuary"))?;
            if !is_file {
                return package.SetText(&value);
            }

            // StorageFile resolves asynchronously. Complete the share request on a worker so the
            // window's STA keeps pumping messages while the file is resolved.
            let deferral = request.GetDeferral()?;
            let value = value.clone();
            let worker_request = request.clone();
            let worker_deferral = deferral.clone();
            if thread::Builder::new()
                .spawn(move || {
                    let apartment = Apartment::init(RO_INIT_MULTITHREADED);
                    let result = apartment.as_ref().map_err(Clone::clone).and_then(|_| {
                        let file = StorageFile::GetFileFromPathAsync(&value)?.join()?;
                        let item = file.cast::<IStorageItem>()?;
                        let items: IIterable<IStorageItem> = vec![Some(item)].into();
                        package.SetStorageItemsReadOnly(&items)
                    });
                    if result.is_err() {
                        let _ = worker_request.FailWithDisplayText(&HSTRING::from(
                            "Estuary couldn't share this file.",
                        ));
                    }
                    let _ = worker_deferral.Complete();
                })
                .is_err()
            {
                let _ = request
                    .FailWithDisplayText(&HSTRING::from("Estuary couldn't share this file."));
                deferral.Complete()?;
            }
            Ok(())
        });
    let token = manager.DataRequested(&handler)?;
    let registration = Handler(manager, token);
    unsafe { interop.ShowShareUIForWindow(window)? };
    HANDLER.with(|handler| handler.replace(Some(registration)));
    Ok(())
}
