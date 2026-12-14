use std::{
    ffi::{CStr, CString, c_char},
    panic::{AssertUnwindSafe, catch_unwind},
};

use serde_json::{Value, json};

use crate::PluginHost;

fn reply(value: Result<Value, String>) -> *mut c_char {
    let body = match value {
        Ok(value) => json!({"ok": true, "value": value}),
        Err(error) => {
            eprintln!("PluginHost: {error}");
            json!({"ok": false, "error": error})
        }
    };
    CString::new(body.to_string())
        .expect("serialized JSON escapes NUL")
        .into_raw()
}

unsafe fn input(pointer: *const c_char) -> Result<Value, String> {
    if pointer.is_null() {
        return Err("null JSON input".into());
    }
    let bytes = unsafe { CStr::from_ptr(pointer) }.to_bytes();
    serde_json::from_slice(bytes).map_err(|error| format!("invalid JSON input: {error}"))
}

/// # Safety
/// `configuration` is a NUL-terminated UTF-8 JSON string; `output` points to
/// writable handle storage. Free returned strings with `sloppy_manager_string_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sloppy_manager_create(
    configuration: *const c_char,
    output: *mut *mut PluginHost,
) -> *mut c_char {
    reply(
        catch_unwind(AssertUnwindSafe(|| {
            if output.is_null() {
                return Err("null output handle".into());
            }
            unsafe {
                *output = std::ptr::null_mut();
            }
            let options = unsafe { input(configuration)? };
            let service = PluginHost::new(
                options["management_directory"]
                    .as_str()
                    .ok_or("Management directory missing")?
                    .into(),
                options["connection_file"]
                    .as_str()
                    .ok_or("Connection file missing")?
                    .into(),
            )?;
            unsafe {
                *output = Box::into_raw(Box::new(service));
            }
            Ok(json!({"abi_version": 1}))
        }))
        .unwrap_or_else(|_| Err("panic at service ABI boundary".into())),
    )
}

/// # Safety
/// `service` is a live handle from `sloppy_manager_create`. Calls and destruction
/// must be serialized by the host. `request` is a NUL-terminated JSON string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sloppy_manager_call(
    service: *mut PluginHost,
    request: *const c_char,
) -> *mut c_char {
    reply(
        catch_unwind(AssertUnwindSafe(|| {
            if service.is_null() {
                return Err("null service handle".into());
            }
            unsafe { &mut *service }.command(unsafe { input(request)? })
        }))
        .unwrap_or_else(|_| Err("panic at service ABI boundary".into())),
    )
}

/// # Safety
/// `service` is a live handle that has not already been destroyed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sloppy_manager_destroy(service: *mut PluginHost) {
    if !service.is_null() {
        let result = catch_unwind(AssertUnwindSafe(|| unsafe {
            drop(Box::from_raw(service));
        }));
        if result.is_err() {
            eprintln!("PluginHost: panic during ABI destruction");
        }
    }
}

/// # Safety
/// `value` is a string returned by this ABI and has not already been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sloppy_manager_string_free(value: *mut c_char) {
    if !value.is_null() {
        unsafe {
            drop(CString::from_raw(value));
        }
    }
}
