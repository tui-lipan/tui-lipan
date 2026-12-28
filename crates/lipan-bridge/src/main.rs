//! CLI entrypoint for `lipan-bridge`.
#![forbid(unsafe_code)]

fn main() -> std::process::ExitCode {
    lipan_bridge::run_cli()
}
