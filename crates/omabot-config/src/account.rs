//! Cuenta del proceso sin consultar HOME ni XDG.

use std::ffi::{CStr, OsString};
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::LazyLock;

pub struct Account {
    pub uid: u32,
    pub home: Option<PathBuf>,
    pub username: Option<OsString>,
}

pub fn system_account() -> &'static Account {
    static ACCOUNT: LazyLock<Account> = LazyLock::new(|| {
        // SAFETY: geteuid no recibe punteros ni modifica memoria del programa.
        let uid = unsafe { libc::geteuid() };
        let mut entry = std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut result = std::ptr::null_mut();
        let mut buffer = vec![0_u8; 16 * 1024];
        // SAFETY: todos los buffers son válidos y permanecen vivos durante la llamada.
        let rc = unsafe {
            libc::getpwuid_r(
                uid,
                entry.as_mut_ptr(),
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                &mut result,
            )
        };
        let (home, username) = if rc == 0 && !result.is_null() {
            // SAFETY: con éxito y resultado no nulo, la entrada está inicializada.
            let entry = unsafe { entry.assume_init() };
            let field = |ptr: *const libc::c_char| {
                (!ptr.is_null()).then(|| {
                    // SAFETY: los campos no nulos son cadenas NUL en el buffer vivo.
                    OsString::from_vec(unsafe { CStr::from_ptr(ptr) }.to_bytes().to_vec())
                })
            };
            (
                field(entry.pw_dir)
                    .map(PathBuf::from)
                    .filter(|path| path.is_absolute()),
                field(entry.pw_name),
            )
        } else {
            (None, None)
        };
        Account {
            uid,
            home,
            username,
        }
    });
    &ACCOUNT
}
