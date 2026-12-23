//! Initialize the selected CPython runtime for every embedded Keeper entry point.
use super::{cstr, Api, Python, Result};
use std::{marker::PhantomData, mem::MaybeUninit, os::unix::ffi::OsStrExt, path::Path, ptr};

impl Python {
    /// Initialize on the main thread with UTF-8 mode before decoding paths or opening streams.
    pub(in super::super) fn new(library: &Path, executable: &Path) -> Result<Self> {
        let path = cstr(library.as_os_str().as_bytes())?;
        let executable = cstr(executable.as_os_str().as_bytes())?;
        // Extension modules resolve Python symbols globally, as under the interpreter.
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL) };
        if handle.is_null() {
            return Err("cannot load the installed Keeper Python shared library".into());
        }
        let api = Api::load(handle)?;
        unsafe {
            let mut config = MaybeUninit::uninit();
            (api.preconfig)(config.as_mut_ptr());
            let mut config = config.assume_init();
            config.utf8_mode = 1;
            if (api.status_exception)((api.preinitialize)(&config)) != 0 {
                return Err("cannot preinitialize Keeper Python in UTF-8 mode".into());
            }
            let name = (api.decode_locale)(executable.as_ptr(), ptr::null_mut());
            if name.is_null() {
                return Err("cannot initialize Keeper Python program name".into());
            }
            // The runtime retains its program name and library until this process exits.
            (api.set_program)(name);
            (api.initialize)(0);
        }
        Ok(Self(api, PhantomData))
    }
}
