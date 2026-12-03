//! C ABI 层。
//!
//! 只有三个导出符号：调用、释放、设置回调。请求与响应都是 UTF-8 JSON 字符串，
//! 因此新增命令不需要动 ABI，也不需要维护结构体布局。

use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{json, Value};

use crate::commands;
use crate::task::TaskEvent;

pub type EventCallback = extern "C" fn(*const c_char);

static CALLBACK: OnceLock<Mutex<Option<EventCallback>>> = OnceLock::new();

fn callback_slot() -> &'static Mutex<Option<EventCallback>> {
    CALLBACK.get_or_init(|| Mutex::new(None))
}

fn response_ok(data: Value) -> String {
    json!({ "ok": true, "data": data }).to_string()
}

fn response_error(code: &str, message: &str) -> String {
    json!({ "ok": false, "error": { "code": code, "message": message } }).to_string()
}

fn into_c_string(text: String) -> *mut c_char {
    // JSON 里不会出现 NUL；万一有，替换掉也比 UB 好
    let sanitized = text.replace('\0', "");
    CString::new(sanitized)
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

fn handle_request(request: &str) -> String {
    let parsed: Value = match serde_json::from_str(request) {
        Ok(value) => value,
        Err(err) => return response_error("decode", &format!("请求不是合法 JSON: {err}")),
    };
    let Some(command) = parsed.get("cmd").and_then(Value::as_str) else {
        return response_error("invalid_argument", "请求缺少 cmd 字段");
    };
    let empty = json!({});
    let args = parsed.get("args").unwrap_or(&empty);

    match commands::dispatch(command, args) {
        Ok(data) => response_ok(data),
        Err(err) => response_error(err.code, &err.message),
    }
}

/// 调用一个命令。
///
/// # Safety
/// `request` 必须是以 NUL 结尾的 UTF-8 字符串；返回值由调用方通过 [`ml_free`] 释放。
#[no_mangle]
pub unsafe extern "C" fn ml_call(request: *const c_char) -> *mut c_char {
    if request.is_null() {
        return into_c_string(response_error("invalid_argument", "request 为空指针"));
    }
    let text = CStr::from_ptr(request).to_string_lossy().into_owned();

    // 任何 panic 都不能跨过 FFI 边界，否则会直接终止宿主进程
    let outcome = catch_unwind(AssertUnwindSafe(|| handle_request(&text)));
    let response = match outcome {
        Ok(response) => response,
        Err(payload) => {
            let detail = payload
                .downcast_ref::<&str>()
                .map(|text| (*text).to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "未知 panic".to_string());
            crate::log_line(&format!("core panic: {detail}"));
            response_error("panic", &format!("核心发生异常: {detail}"))
        }
    };
    into_c_string(response)
}

/// 释放 [`ml_call`] 返回的字符串。
///
/// # Safety
/// `ptr` 必须是 [`ml_call`] 返回且尚未释放的指针，或空指针。
#[no_mangle]
pub unsafe extern "C" fn ml_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(CString::from_raw(ptr));
    }
}

fn forward(event: &TaskEvent) {
    let Some(callback) = callback_slot().lock().ok().and_then(|slot| *slot) else {
        return;
    };
    let payload = match serde_json::to_string(event) {
        Ok(text) => text,
        Err(_) => return,
    };
    let Ok(text) = CString::new(payload) else {
        return;
    };
    let _ = catch_unwind(AssertUnwindSafe(|| callback(text.as_ptr())));
}

/// 注册进度回调。传 `None` 取消注册。
///
/// 回调在后台线程上被调用，参数只在调用期间有效，实现方必须立刻复制内容。
#[no_mangle]
pub extern "C" fn ml_set_event_callback(callback: Option<EventCallback>) {
    if let Ok(mut slot) = callback_slot().lock() {
        *slot = callback;
    }
    commands::set_event_sink(if callback.is_some() {
        Some(Arc::new(|event: TaskEvent| forward(&event)))
    } else {
        None
    });
}

/// 供诊断使用：返回核心里程碑字符串，调用方无需释放（静态字符串）。
#[no_mangle]
pub extern "C" fn ml_core_version() -> *const c_char {
    static VERSION: OnceLock<CString> = OnceLock::new();
    VERSION
        .get_or_init(|| {
            CString::new(env!("CARGO_PKG_VERSION")).unwrap_or_else(|_| CString::new("0").unwrap())
        })
        .as_ptr()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ok_response_is_wrapped() {
        let text = handle_request(r#"{"cmd":"core.info"}"#);
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["ok"], true);
        assert!(value["data"]["version"].is_string());
    }

    #[test]
    fn unknown_command_maps_to_error_envelope() {
        let text = handle_request(r#"{"cmd":"does.not.exist"}"#);
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["ok"], false);
        assert_eq!(value["error"]["code"], "invalid_argument");
    }

    #[test]
    fn broken_json_is_reported_not_panicked() {
        let text = handle_request("not json");
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["error"]["code"], "decode");
    }

    #[test]
    fn missing_cmd_is_reported() {
        let text = handle_request(r#"{"args":{}}"#);
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["error"]["code"], "invalid_argument");
    }

    #[test]
    fn round_trips_through_ffi_and_frees() {
        let request = CString::new(r#"{"cmd":"catalog.list"}"#).unwrap();
        // SAFETY: 请求是合法 C 字符串；返回指针随后用 ml_free 释放
        unsafe {
            let answer = ml_call(request.as_ptr());
            assert!(!answer.is_null());
            let text = CStr::from_ptr(answer).to_string_lossy().into_owned();
            ml_free(answer);
            let value: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(value["ok"], true);
            assert_eq!(value["data"].as_array().unwrap().len(), 12);
        }
    }

    #[test]
    fn null_pointer_is_rejected() {
        // SAFETY: 显式传入空指针，函数内部已做判空
        unsafe {
            let answer = ml_call(std::ptr::null());
            assert!(!answer.is_null());
            let text = CStr::from_ptr(answer).to_string_lossy().into_owned();
            ml_free(answer);
            assert!(text.contains("invalid_argument"));
        }
    }
}
