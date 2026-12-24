//! Low-level library that encapsulates the FFI interfaces from the `windows-service` crate
//! in a way that does not require every service binary to call `define_windows_service!`.

use core::fmt;
use std::ffi::OsString;

use once_cell::sync::OnceCell;
use windows_service::define_windows_service;
use windows_service::service_dispatcher;

/// The signature for the service `main()` function or closure that can be
/// injected into the FFI service main entrypoint function via `set_service_main`.
pub type FfiServiceMainFn = dyn Fn(Vec<OsString>) + Sync + Send;

static SERVICE_MAIN: OnceCell<Box<FfiServiceMainFn>> = OnceCell::new();

/// Custom error type for signaling that injection of the global `SERVICE_MAIN`
/// `OnceCell` failed.
#[derive(Debug, Clone, PartialEq)]
pub enum FFIServiceMainError {
    FailedToSetGlobalServiceMain,
}

impl fmt::Display for FFIServiceMainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self, f)
    }
}

/// Inject a [`FfiServiceMainFn`] as the entrypoint for Windows services in this process.
/// This injection can only be called once per process.
///
/// ```rust
/// use universal_service::windows_ffi_service_main::set_service_main;
/// set_service_main(Box::new(move |_| println!("do nothing"))).expect("service main already set");
/// ```
pub fn set_service_main(f: Box<FfiServiceMainFn>) -> Result<(), FFIServiceMainError> {
    SERVICE_MAIN
        .set(f)
        .or(Err(FFIServiceMainError::FailedToSetGlobalServiceMain))
}

fn service_main(args: Vec<OsString>) {
    let main = SERVICE_MAIN.get().expect("SERVICE_MAIN not initialized");
    main(args);
}

// creates the extern "system" fn {...}
define_windows_service!(ffi_service_main, service_main);

/// Start the injected service main function into the Windows Service manager. You can use this
/// dispatch function directly if the core service functions are not suitable.
///
/// This function cannot report an error, because it returns `()`. It returns at once if the
/// service control dispatcher fails to start, for example because the Windows Service manager
/// did not start this process. [`run_simple_service`](crate::windows_simple_service::run_simple_service)
/// returns this error to its caller.
pub fn dispatch_main(service_name: String) {
    // The public signature has no way to return the error. See the doc comment.
    let _ = dispatch(service_name);
}

/// Start the service control dispatcher and return its result.
pub(crate) fn dispatch(service_name: String) -> windows_service::Result<()> {
    service_dispatcher::start(service_name, ffi_service_main)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::sync::Arc;
    use std::sync::Mutex;

    use super::dispatch;
    use super::service_main;
    use super::SERVICE_MAIN;

    #[test]
    fn test_dispatch_fails_outside_service_manager() {
        // The test process is not started by the Windows Service manager, so
        // StartServiceCtrlDispatcherW fails at once and the error must be returned.
        assert!(dispatch("universal_service_test".to_owned()).is_err());
    }

    #[test]
    fn test_service_main_fn() {
        let count: Arc<Mutex<usize>> = Arc::new(Mutex::new(0));
        let inner_count = count.clone();
        let test_main = Box::new(move |_: Vec<OsString>| {
            let mut count = inner_count.lock().expect("failed to lock");
            *count += 1;
        });
        match SERVICE_MAIN.set(test_main) {
            Ok(_) => (),
            Err(_) => panic!("failed to set test_main"),
        }
        service_main(vec![]);
        assert_eq!(*count.lock().expect("inner"), 1);
    }
}
