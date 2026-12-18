//! Bind the installed Keeper interpreter only when running the offline preview.
//! Calls go to existing Python objects. The regular CLI has no libpython dependency.
mod trace;

use libc::{c_char, c_int, c_long, c_void, wchar_t};
use std::{ffi::CString, marker::PhantomData, os::unix::ffi::OsStrExt, path::Path, ptr, rc::Rc};

pub(super) type Result<T> = std::result::Result<T, String>;
type Raw = *mut c_void;
type TraceFn = unsafe extern "C" fn(Raw, Raw, c_int, Raw) -> c_int;

macro_rules! python_api {
    ($($field:ident : $symbol:literal => $function:ty),+ $(,)?) => {
        struct Api { $( $field: $function, )+ }
        impl Api {
            /// Resolve the public CPython C API on the interpreter selected for this process.
            fn load(handle: Raw) -> Result<Self> {
                Ok(Self { $($field: {
                    // Each declaration names the public C signature of the resolved symbol.
                    let address = unsafe { libc::dlsym(handle, concat!($symbol, "\0").as_ptr().cast()) };
                    if address.is_null() {
                        return Err(format!("Keeper Python is missing {}", $symbol));
                    }
                    unsafe { std::mem::transmute::<Raw, $function>(address) }
                },)+ })
            }
        }
    };
}

python_api! {
    initialize: "Py_InitializeEx" => unsafe extern "C" fn(c_int),
    decode_locale: "Py_DecodeLocale" => unsafe extern "C" fn(*const c_char, *mut usize) -> *mut wchar_t,
    set_program: "Py_SetProgramName" => unsafe extern "C" fn(*const wchar_t),
    import: "PyImport_ImportModule" => unsafe extern "C" fn(*const c_char) -> Raw,
    attr: "PyObject_GetAttrString" => unsafe extern "C" fn(Raw, *const c_char) -> Raw,
    set_attr: "PyObject_SetAttrString" => unsafe extern "C" fn(Raw, *const c_char, Raw) -> c_int,
    call: "PyObject_Call" => unsafe extern "C" fn(Raw, Raw, Raw) -> Raw,
    tuple: "PyTuple_New" => unsafe extern "C" fn(isize) -> Raw,
    tuple_set: "PyTuple_SetItem" => unsafe extern "C" fn(Raw, isize, Raw) -> c_int,
    dict: "PyDict_New" => unsafe extern "C" fn() -> Raw,
    dict_set: "PyDict_SetItemString" => unsafe extern "C" fn(Raw, *const c_char, Raw) -> c_int,
    string: "PyUnicode_FromStringAndSize" => unsafe extern "C" fn(*const c_char, isize) -> Raw,
    utf8: "PyUnicode_AsUTF8AndSize" => unsafe extern "C" fn(Raw, *mut isize) -> *const c_char,
    integer: "PyLong_FromLong" => unsafe extern "C" fn(c_long) -> Raw,
    incref: "Py_IncRef" => unsafe extern "C" fn(Raw),
    decref: "Py_DecRef" => unsafe extern "C" fn(Raw),
    clear: "PyErr_Clear" => unsafe extern "C" fn(),
    fetch_error: "PyErr_Fetch" => unsafe extern "C" fn(*mut Raw, *mut Raw, *mut Raw),
    normalize_error: "PyErr_NormalizeException" => unsafe extern "C" fn(*mut Raw, *mut Raw, *mut Raw),
    display_error: "PyErr_Display" => unsafe extern "C" fn(Raw, Raw, Raw),
    set_trace: "PyEval_SetTrace" => unsafe extern "C" fn(Option<TraceFn>, Raw),
    frame_code: "PyFrame_GetCode" => unsafe extern "C" fn(Raw) -> Raw,
    tuple_item: "PyTuple_GetItem" => unsafe extern "C" fn(Raw, isize) -> Raw,
}

pub(super) struct Python(Api, PhantomData<Rc<()>>);
pub(super) struct Object<'py> {
    python: &'py Python,
    value: Raw,
}

impl Python {
    /// Initialize the configured interpreter on the CLI's main thread, retaining its library.
    pub(super) fn new(library: &Path, executable: &Path) -> Result<Self> {
        let path = cstr(library.as_os_str().as_bytes())?;
        let executable = cstr(executable.as_os_str().as_bytes())?;
        // Extension modules resolve Python symbols globally, as they do under the interpreter.
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL) };
        if handle.is_null() {
            return Err("cannot load the installed Keeper Python shared library".into());
        }
        let api = Api::load(handle)?;
        let name = unsafe { (api.decode_locale)(executable.as_ptr(), ptr::null_mut()) };
        if name.is_null() {
            return Err("cannot initialize Keeper Python program name".into());
        }
        // The runtime retains its program name and library until this CLI process exits.
        unsafe {
            (api.set_program)(name);
            (api.initialize)(0);
        }
        Ok(Self(api, PhantomData))
    }

    /// Import a module using the configured interpreter's installed packages.
    pub(super) fn module(&self, name: &str) -> Result<Object<'_>> {
        self.object(unsafe { (self.0.import)(cstr(name)?.as_ptr()) }, name)
    }

    /// Build a Unicode argument without evaluating source.
    pub(super) fn text(&self, value: &str) -> Result<Object<'_>> {
        self.object(
            unsafe { (self.0.string)(value.as_ptr().cast(), value.len() as isize) },
            "string",
        )
    }

    /// Build an integer argument.
    pub(super) fn int(&self, value: c_long) -> Result<Object<'_>> {
        self.object(unsafe { (self.0.integer)(value) }, "integer")
    }

    /// Decode Python's JSON text with normal Rust ownership.
    pub(super) fn decode(&self, value: &Object<'_>) -> Result<String> {
        let mut length = 0;
        let address = unsafe { (self.0.utf8)(value.value, &mut length) };
        if address.is_null() {
            return Err(self.error("read text"));
        }
        let bytes = unsafe { std::slice::from_raw_parts(address.cast(), length as usize) };
        String::from_utf8(bytes.to_vec()).map_err(|_| "Keeper Python returned invalid text".into())
    }

    /// Convert an owned C API result into a reference tied to this interpreter.
    fn object(&self, value: Raw, operation: &str) -> Result<Object<'_>> {
        if value.is_null() {
            return Err(self.error(operation));
        }
        Ok(Object {
            python: self,
            value,
        })
    }

    /// Print the actual exception and traceback, preserving the Rust operation context.
    fn error(&self, operation: &str) -> String {
        let (mut kind, mut value, mut traceback) =
            (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
        unsafe {
            (self.0.fetch_error)(&mut kind, &mut value, &mut traceback);
            if !kind.is_null() {
                (self.0.normalize_error)(&mut kind, &mut value, &mut traceback);
                if !kind.is_null() && !value.is_null() {
                    (self.0.display_error)(kind, value, traceback);
                }
                for object in [kind, value, traceback]
                    .into_iter()
                    .filter(|value| !value.is_null())
                {
                    (self.0.decref)(object);
                }
            }
            (self.0.clear)();
        }
        format!("Keeper Python failed to {operation}")
    }
}

impl<'py> Object<'py> {
    /// Look up an existing attribute.
    pub(super) fn attr(&self, name: &str) -> Result<Self> {
        self.python.object(
            unsafe { (self.python.0.attr)(self.value, cstr(name)?.as_ptr()) },
            name,
        )
    }

    /// Set an argument or field on a private Python object.
    pub(super) fn set(&self, name: &str, value: &Self) -> Result<()> {
        let rc = unsafe { (self.python.0.set_attr)(self.value, cstr(name)?.as_ptr(), value.value) };
        if rc != 0 {
            return Err(self.python.error(name));
        }
        Ok(())
    }

    /// Call an existing function with positional and keyword arguments.
    pub(super) fn call(&self, args: &[&Self], kwargs: &[(&str, &Self)]) -> Result<Self> {
        let py = self.python;
        let positional = py.object(unsafe { (py.0.tuple)(args.len() as isize) }, "arguments")?;
        let keywords = py.object(unsafe { (py.0.dict)() }, "keywords")?;
        for (index, arg) in args.iter().enumerate() {
            // PyTuple_SetItem consumes one reference, so leave the caller's handle intact.
            unsafe { (py.0.incref)(arg.value) };
            if unsafe { (py.0.tuple_set)(positional.value, index as isize, arg.value) } != 0 {
                return Err(py.error("set argument"));
            }
        }
        for (key, arg) in kwargs {
            if unsafe { (py.0.dict_set)(keywords.value, cstr(key)?.as_ptr(), arg.value) } != 0 {
                return Err(py.error("set keyword"));
            }
        }
        py.object(
            unsafe { (py.0.call)(self.value, positional.value, keywords.value) },
            "call existing Keeper function",
        )
    }

    /// Call an existing method by name.
    pub(super) fn method(&self, name: &str, args: &[&Self]) -> Result<Self> {
        self.attr(name)?
            .call(args, &[])
            .map_err(|error| format!("{name}: {error}"))
    }
}

impl Drop for Object<'_> {
    fn drop(&mut self) {
        unsafe { (self.python.0.decref)(self.value) };
    }
}

/// Encode an OS path or API identifier as a C string.
fn cstr(text: impl AsRef<[u8]>) -> Result<CString> {
    CString::new(text.as_ref()).map_err(|_| "unexpected NUL in Keeper Python input".into())
}
