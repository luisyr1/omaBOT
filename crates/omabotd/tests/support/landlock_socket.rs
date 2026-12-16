use std::{os::unix::net::UnixStream, path::Path};

pub fn only_tools(dir: &Path) -> bool {
    UnixStream::connect(dir.join("omabot.sock.mcp")).is_ok()
        && UnixStream::connect(dir.join("omabot.sock"))
            .is_err_and(|e| e.raw_os_error() == Some(libc::EACCES))
}
