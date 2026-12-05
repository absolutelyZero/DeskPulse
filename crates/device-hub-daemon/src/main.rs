use device_hub_protocol::{HubSnapshot, ServiceState};
use std::{ffi::OsStr, io, path::PathBuf, process::ExitCode};

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let result = match (args.next().as_deref(), args.next(), args.next()) {
        (Some(flag), None, None) if flag == OsStr::new("--check") => {
            serde_json::to_string(&HubSnapshot::new(ServiceState::Idle))
                .map(|json| println!("{json}"))
                .map_err(io::Error::other)
        }
        (Some(flag), Some(path), None) if flag == OsStr::new("--serve") => {
            let runtime = PathBuf::from(path);
            if !runtime.is_absolute() {
                eprintln!("Runtime directory must be absolute");
                return ExitCode::from(2);
            }
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .and_then(|executor| executor.block_on(device_hub_api::serve(&runtime)))
        }
        _ => {
            eprintln!("Usage: device-hub-daemon --check | --serve <runtime-directory>");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
