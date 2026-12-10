use std::ffi::OsStr;
use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Stdio};

pub(super) fn sources(
    julia: &Path,
    depot: Option<&OsStr>,
    offline: bool,
    rows: &[(String, String, String)],
) -> io::Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    for (name, uuid, _) in rows {
        if name.is_empty()
            || matches!(name.as_str(), "." | "..")
            || name.contains(['/', '\\', ':', '\t', '\r', '\n', '\0'])
        {
            return Err(io::Error::other(format!("invalid package name {name:?}")));
        }
        uuid::Uuid::parse_str(uuid).map_err(io::Error::other)?;
    }
    let mut command = Command::new(julia);
    command
        .args(["--startup-file=no", "-e", include_str!("fetch.jl")])
        .env("JULIA_LOAD_PATH", "@stdlib")
        .env("JULIA_PKG_PRECOMPILE_AUTO", "0")
        .stdin(Stdio::piped());
    if let Some(depot) = depot {
        command.env("JULIA_DEPOT_PATH", depot);
    }
    if offline {
        command.env("JULIA_PKG_OFFLINE", "true");
    }
    let mut child = command.spawn()?;
    let sent = {
        let mut stdin = child.stdin.take().expect("piped stdin");
        rows.iter()
            .try_for_each(|(name, uuid, tree)| writeln!(stdin, "{name}\t{uuid}\t{tree}"))
    };
    let status = child.wait()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "Julia package source fetch failed ({status})"
        )));
    }
    sent
}
