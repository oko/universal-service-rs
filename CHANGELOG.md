# Changelog

## 0.1.1 (unreleased)

### Fixed

- `default_event_handler` no longer panics when it receives a Stop request after the service main function returned. Before, the panic aborted the process. Now the handler returns `NoError`.
- When the service main function returns an error, the service now reports the `Stopped` state to the Windows Service manager. Before, the service stayed in the `Running` state.
- `run_simple_service` no longer discards the error from the service control dispatcher.

### Changed behavior

- On Windows, `run_simple_service` and `universal_service_main` now return an error when one of these fails: the service control dispatcher, the service status report, or the service main function. Before, they returned `Ok(())`. On other platforms, `universal_service_main` already returned the error from the service main function.
- When a service fails, it reports the `Stopped` state with a service-specific exit code of 1. The Windows Service manager logs this failure (event ID 7024) and can apply the recovery actions that are set for the service.
- `dispatch_main` and the function from `make_simple_service_runner` return `()`, so they still cannot return errors. Their doc comments now say this.

The public API did not change.

## 0.1.0

- First release.
