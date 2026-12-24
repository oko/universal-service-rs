# `universal-service-rs`

The `universal-service` crate provides building blocks for creating service binaries across operating system platforms.

On Windows, the binary detects whether the Windows Service manager started it. If so, it runs as a Windows Service. If not, it runs as a normal foreground process. On other platforms, it always runs as a normal foreground process. In both cases, Ctrl-C or a service stop request sends a shutdown signal to your main function.

API documentation is on [docs.rs](https://docs.rs/universal-service).

# Usage

```toml
[dependencies]
universal-service = "0.1"
```

```rust
use std::sync::mpsc::Receiver;
use universal_service::universal_service_main;

fn main() -> anyhow::Result<()> {
    universal_service_main("my_service".to_owned(), Box::new(real_main))
}

fn real_main(
    shutdown_rx: Receiver<()>,
    _binary_args: Vec<String>,
    _start_parameters: Option<Vec<String>>,
) -> anyhow::Result<()> {
    // Do work here until a shutdown signal arrives.
    let _ = shutdown_rx.recv();
    Ok(())
}
```

# Example

See `examples/service.rs` for a fully functional demo service:

```
cargo build --example service
```

On Windows, you can demonstrate the native Windows Service integration. Build the example first in a normal (unprivileged) terminal. Then run this script from the repository root as Administrator:

```
.\example-service-test.ps1
```

# License

MIT. See [LICENSE](LICENSE).
