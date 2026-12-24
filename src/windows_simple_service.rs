//! Provides building blocks for "simple" services on Windows.
use anyhow::Context;
use std::ffi::OsString;
use std::sync::mpsc::channel;
use std::sync::mpsc::Receiver;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::time::Duration;
use windows_service::service::ServiceControl;
use windows_service::service::ServiceControlAccept;
use windows_service::service::ServiceExitCode;
use windows_service::service::ServiceState;
use windows_service::service::ServiceStatus;
use windows_service::service::ServiceType;
use windows_service::service_control_handler;
use windows_service::service_control_handler::ServiceControlHandlerResult;

use crate::windows_ffi_service_main::dispatch;
use crate::windows_ffi_service_main::set_service_main;
use crate::windows_ffi_service_main::FfiServiceMainFn;
use crate::ServiceMain;

pub type EventHandlerFactory<T> = dyn Fn(Sender<T>) -> Box<EventHandler>;
pub type EventHandler = dyn Fn(ServiceControl) -> ServiceControlHandlerResult + Send;

/// Generate a default event handler for Windows Service control events. Sends `()`
/// to `close_sender` when a stop control event is received.
///
/// If the receiver of `close_sender` no longer exists (for example, because the service
/// main function already returned), the stop event is still acknowledged and nothing panics.
pub fn default_event_handler(close_sender: Sender<()>) -> Box<EventHandler> {
    Box::new(
        move |control_event: ServiceControl| -> ServiceControlHandlerResult {
            match control_event {
                ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
                ServiceControl::Stop => {
                    // A send error means the receiver is gone, so the service is already
                    // stopping. The stop request still succeeds.
                    let _ = close_sender.send(());
                    ServiceControlHandlerResult::NoError
                }
                _ => ServiceControlHandlerResult::NotImplemented,
            }
        },
    )
}

/// Exit code reported to the Windows Service manager when the service fails.
///
/// `ServiceSpecific` makes the Windows Service manager log the failure (event 7024) and
/// apply the configured recovery actions for failed services.
const SERVICE_FAILURE_EXIT_CODE: ServiceExitCode = ServiceExitCode::ServiceSpecific(1);

/// Holds the first error from a service run, so [`run_simple_service`] can return it.
type ErrorSlot = Arc<Mutex<Option<anyhow::Error>>>;

/// Create an [`FfiServiceMainFn`] for a service with a given name and [`ServiceMain`] core function.
/// You should usually use [`run_simple_service`] instead.
///
/// If the service fails to report its status, or `service_main` returns an error, the
/// service reports the `Stopped` state with a service-specific exit code of 1. The
/// returned function cannot return the error itself. [`run_simple_service`] returns it.
pub fn make_simple_service_runner(
    service_name: String,
    service_main: Box<ServiceMain<()>>,
) -> Box<FfiServiceMainFn> {
    make_service_runner(service_name, service_main, ErrorSlot::default())
}

/// Same as [`make_simple_service_runner`], but stores the first error in `error_slot`.
fn make_service_runner(
    service_name: String,
    service_main: Box<ServiceMain<()>>,
    error_slot: ErrorSlot,
) -> Box<FfiServiceMainFn> {
    Box::new(move |start_params: Vec<OsString>| {
        let (shutdown_tx, shutdown_rx) = channel();

        let event_handler = default_event_handler(shutdown_tx);

        let status_handle =
            match service_control_handler::register(service_name.as_str(), event_handler) {
                Ok(status_handle) => status_handle,
                Err(err) => {
                    // Without a status handle, the service cannot report anything to the
                    // Windows Service manager.
                    store_error(
                        &error_slot,
                        anyhow::Error::new(err)
                            .context("failed to register the service control handler"),
                    );
                    return;
                }
            };

        run_registered_service(
            service_main.as_ref(),
            shutdown_rx,
            start_params,
            |status| status_handle.set_service_status(status),
            &error_slot,
        );
    })
}

/// Report the `Running` state, run `service_main`, then always report the `Stopped` state.
/// The `Stopped` state has a failure exit code if a step failed. Errors go to `error_slot`.
fn run_registered_service(
    service_main: &ServiceMain<()>,
    shutdown_rx: Receiver<()>,
    start_params: Vec<OsString>,
    mut set_status: impl FnMut(ServiceStatus) -> windows_service::Result<()>,
    error_slot: &Mutex<Option<anyhow::Error>>,
) {
    let result = set_status(service_status(
        ServiceState::Running,
        ServiceControlAccept::STOP,
        ServiceExitCode::Win32(0),
    ))
    .context("failed to report the Running service state")
    .and_then(|()| {
        let start_params = start_params
            .iter()
            .map(|os| os.to_string_lossy().to_string())
            .collect();
        service_main(shutdown_rx, std::env::args().collect(), Some(start_params))
    });

    let exit_code = match result {
        Ok(()) => ServiceExitCode::Win32(0),
        Err(err) => {
            // Store the error before the Stopped state is reported. After that, the service
            // dispatcher can return and run_simple_service reads the slot.
            store_error(error_slot, err);
            SERVICE_FAILURE_EXIT_CODE
        }
    };

    if let Err(err) = set_status(service_status(
        ServiceState::Stopped,
        ServiceControlAccept::empty(),
        exit_code,
    )) {
        store_error(
            error_slot,
            anyhow::Error::new(err).context("failed to report the Stopped service state"),
        );
    }
}

fn service_status(
    current_state: ServiceState,
    controls_accepted: ServiceControlAccept,
    exit_code: ServiceExitCode,
) -> ServiceStatus {
    ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state,
        controls_accepted,
        exit_code,
        checkpoint: 0,
        wait_hint: Duration::default(),
        process_id: None,
    }
}

/// Store `err` in `error_slot`, unless the slot already holds an earlier error.
fn store_error(error_slot: &Mutex<Option<anyhow::Error>>, err: anyhow::Error) {
    let mut slot = error_slot.lock().unwrap_or_else(PoisonError::into_inner);
    if slot.is_none() {
        *slot = Some(err);
    }
}

/// Run a ServiceMain function as a simple Windows Service. "Simple" in this case
/// means it only responds to the ServiceControl::Stop event and is run as a
/// standalone process.
///
/// Returns an error if the service control dispatcher fails to start, if the service
/// fails to report its status, or if `service_main` returns an error.
pub fn run_simple_service(
    service_name: String,
    service_main: Box<ServiceMain<()>>,
) -> anyhow::Result<()> {
    let error_slot = ErrorSlot::default();
    set_service_main(make_service_runner(
        service_name.clone(),
        service_main,
        error_slot.clone(),
    ))
    .expect("failed to set service main");
    dispatch(service_name).context("failed to start the Windows service control dispatcher")?;
    let service_error = error_slot
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    match service_error {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::io;
    use std::sync::mpsc::channel;
    use std::sync::Arc;
    use std::sync::Mutex;

    use windows_service::service::ServiceControl;
    use windows_service::service::ServiceExitCode;
    use windows_service::service::ServiceState;
    use windows_service::service::ServiceStatus;
    use windows_service::service_control_handler::ServiceControlHandlerResult;

    use super::default_event_handler;
    use super::run_registered_service;
    use super::SERVICE_FAILURE_EXIT_CODE;
    use crate::ServiceMain;

    /// Run `run_registered_service` with a fake status reporter. `fail_state` makes the
    /// reporter fail for that state. Returns the reported states and exit codes, and the
    /// stored error.
    fn run_with_fake_status(
        service_main: &ServiceMain<()>,
        fail_state: Option<ServiceState>,
    ) -> (Vec<(ServiceState, ServiceExitCode)>, Option<anyhow::Error>) {
        let (_shutdown_tx, shutdown_rx) = channel();
        let mut reported = Vec::new();
        let error_slot = Mutex::new(None);
        run_registered_service(
            service_main,
            shutdown_rx,
            vec![OsString::from("param")],
            |status: ServiceStatus| {
                reported.push((status.current_state, status.exit_code));
                if Some(status.current_state) == fail_state {
                    Err(windows_service::Error::Winapi(
                        io::Error::from_raw_os_error(5),
                    ))
                } else {
                    Ok(())
                }
            },
            &error_slot,
        );
        (reported, error_slot.into_inner().unwrap())
    }

    #[test]
    fn run_registered_service_success() {
        let start_params = Arc::new(Mutex::new(None));
        let main_start_params = start_params.clone();
        let service_main = move |_rx, _args, params: Option<Vec<String>>| {
            *main_start_params.lock().unwrap() = params;
            Ok(())
        };
        let (reported, error) = run_with_fake_status(&service_main, None);
        assert_eq!(
            reported,
            vec![
                (ServiceState::Running, ServiceExitCode::Win32(0)),
                (ServiceState::Stopped, ServiceExitCode::Win32(0)),
            ]
        );
        assert!(error.is_none());
        assert_eq!(
            *start_params.lock().unwrap(),
            Some(vec!["param".to_owned()])
        );
    }

    #[test]
    fn run_registered_service_main_error_reports_stopped_with_failure() {
        let service_main = |_rx, _args, _params| Err(anyhow::anyhow!("service main failed"));
        let (reported, error) = run_with_fake_status(&service_main, None);
        assert_eq!(
            reported,
            vec![
                (ServiceState::Running, ServiceExitCode::Win32(0)),
                (ServiceState::Stopped, SERVICE_FAILURE_EXIT_CODE),
            ]
        );
        assert_eq!(error.unwrap().to_string(), "service main failed");
    }

    #[test]
    fn run_registered_service_running_status_error_skips_main() {
        let called = Arc::new(Mutex::new(false));
        let main_called = called.clone();
        let service_main = move |_rx, _args, _params| {
            *main_called.lock().unwrap() = true;
            Ok(())
        };
        let (reported, error) = run_with_fake_status(&service_main, Some(ServiceState::Running));
        assert_eq!(
            reported,
            vec![
                (ServiceState::Running, ServiceExitCode::Win32(0)),
                (ServiceState::Stopped, SERVICE_FAILURE_EXIT_CODE),
            ]
        );
        assert!(!*called.lock().unwrap());
        assert_eq!(
            error.unwrap().to_string(),
            "failed to report the Running service state"
        );
    }

    #[test]
    fn run_registered_service_stopped_status_error_is_stored() {
        let service_main = |_rx, _args, _params| Ok(());
        let (reported, error) = run_with_fake_status(&service_main, Some(ServiceState::Stopped));
        assert_eq!(reported.len(), 2);
        assert_eq!(
            error.unwrap().to_string(),
            "failed to report the Stopped service state"
        );
    }

    #[test]
    fn run_registered_service_keeps_first_error() {
        let service_main = |_rx, _args, _params| Err(anyhow::anyhow!("service main failed"));
        let (_, error) = run_with_fake_status(&service_main, Some(ServiceState::Stopped));
        assert_eq!(error.unwrap().to_string(), "service main failed");
    }

    #[test]
    fn default_event_handler_stop_sends_shutdown() {
        let (tx, rx) = channel();
        let handler = default_event_handler(tx);
        assert!(matches!(
            handler(ServiceControl::Stop),
            ServiceControlHandlerResult::NoError
        ));
        assert_eq!(rx.try_recv(), Ok(()));
    }

    #[test]
    fn default_event_handler_stop_without_receiver_does_not_panic() {
        let (tx, rx) = channel();
        drop(rx);
        let handler = default_event_handler(tx);
        assert!(matches!(
            handler(ServiceControl::Stop),
            ServiceControlHandlerResult::NoError
        ));
        // A second stop request must not panic either.
        assert!(matches!(
            handler(ServiceControl::Stop),
            ServiceControlHandlerResult::NoError
        ));
    }

    #[test]
    fn default_event_handler_other_events() {
        let (tx, rx) = channel();
        let handler = default_event_handler(tx);
        assert!(matches!(
            handler(ServiceControl::Interrogate),
            ServiceControlHandlerResult::NoError
        ));
        assert!(matches!(
            handler(ServiceControl::Pause),
            ServiceControlHandlerResult::NotImplemented
        ));
        assert!(rx.try_recv().is_err());
    }
}
