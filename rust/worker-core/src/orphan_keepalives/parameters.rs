use super::{basic, Handle, Shape};
use std::{
    ffi::c_void,
    mem::size_of,
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    System::{
        Diagnostics::Debug::ReadProcessMemory, SystemInformation::IMAGE_FILE_MACHINE_AMD64,
        Threading::IsWow64Process2,
    },
    UI::Shell::CommandLineToArgvW,
};

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: usize,
}

/// Find the address of process parameters for the supported process layout.
fn address(handle: &Handle) -> Option<usize> {
    let (mut guest, mut native) = (0, 0);
    // SAFETY: both architecture selectors are writable.
    if unsafe { IsWow64Process2(handle.0, &mut guest, &mut native) } == 0
        || guest != 0
        || native != IMAGE_FILE_MACHINE_AMD64
    {
        return None;
    }
    read_value::<usize>(handle, basic(handle)?.peb.checked_add(0x20)?)
}

/// Read cwd and the exact command shape before a keepalive can be stopped.
pub(super) fn parameters(handle: &Handle) -> Option<(PathBuf, Shape)> {
    let params = address(handle)?;
    let image = PathBuf::from(read_string(handle, params.checked_add(0x60)?)?);
    let shape = Shape::image(image.file_name()?.to_str()?)?;
    let argv = read_string(handle, params.checked_add(0x70)?)?;
    if !expected_arguments(&argv, shape) {
        return None;
    }
    Some((cwd_at(handle, params)?, shape))
}

/// Read the checkout protection path without inspecting command-line arguments.
pub(super) fn cwd(handle: &Handle) -> Option<PathBuf> {
    cwd_at(handle, address(handle)?)
}

/// Read the current directory from the already identified process parameters.
fn cwd_at(handle: &Handle, params: usize) -> Option<PathBuf> {
    read_string(handle, params.checked_add(0x38)?).map(PathBuf::from)
}

/// Parse the Windows argv and require the exact keepalive argument list.
fn expected_arguments(text: &str, shape: Shape) -> bool {
    let wide: Vec<_> = text.encode_utf16().chain([0]).collect();
    let mut count = 0;
    // SAFETY: a terminated string and a writable count are passed to the API.
    let argument_block = unsafe { CommandLineToArgvW(wide.as_ptr(), &mut count) };
    if argument_block.is_null() {
        return false;
    }
    // SAFETY: the API owns count pointers and each points to a terminated string.
    unsafe {
        let args = std::slice::from_raw_parts(argument_block, count as usize);
        let argument = |ptr: *mut u16| {
            let len = (0..).find(|&index| *ptr.add(index) == 0).unwrap();
            String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
        };
        let result = args.first().is_some_and(|&ptr| {
            let image = argument(ptr);
            Path::new(&image)
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(Shape::image)
                == Some(shape)
                && args[1..]
                    .iter()
                    .map(|&ptr| argument(ptr))
                    .eq(shape.arguments().iter().copied())
        });
        LocalFree(argument_block.cast());
        result
    }
}

/// Read an integer or plain integer-field structure from the target process.
fn read_value<T: RemoteValue>(handle: &Handle, address: usize) -> Option<T> {
    let mut value = std::mem::MaybeUninit::<T>::uninit();
    read(handle, address, value.as_mut_ptr().cast(), size_of::<T>())?;
    // SAFETY: a full read initialized the bytes of a type valid for all bit patterns.
    Some(unsafe { value.assume_init() })
}

trait RemoteValue {}
impl RemoteValue for usize {}
impl RemoteValue for UnicodeString {}

/// Read one counted UTF-16 process parameter, refusing malformed descriptors.
fn read_string(handle: &Handle, address: usize) -> Option<String> {
    let value: UnicodeString = read_value(handle, address)?;
    if value.length == 0 || !value.length.is_multiple_of(2) || value.length > value.maximum_length {
        return None;
    }
    let mut buffer = vec![0u16; usize::from(value.length / 2)];
    read(
        handle,
        value.buffer,
        buffer.as_mut_ptr().cast(),
        usize::from(value.length),
    )?;
    let text = String::from_utf16(&buffer).ok()?;
    (!text.contains('\0')).then_some(text)
}

/// Copy exactly size bytes from the process handle into the supplied valid buffer.
fn read(handle: &Handle, address: usize, output: *mut c_void, size: usize) -> Option<()> {
    if address == 0 {
        return None;
    }
    let mut written = 0;
    // SAFETY: the callers supply a writable buffer of the stated size.
    let ok = unsafe {
        ReadProcessMemory(
            handle.0,
            address as *const c_void,
            output,
            size,
            &mut written,
        )
    };
    (ok != 0 && written == size).then_some(())
}
