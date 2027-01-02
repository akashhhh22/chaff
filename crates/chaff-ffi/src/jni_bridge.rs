//! Panic-safe JNI exports for Kotlin `com.chaff.app.nativebridge.ChaffNative` (`REQ-AND-003`, `REQ-AND-005`).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::jstring;

use crate::contract::{
    chaff_version_json, diff_cache_json, finalize_from_cache_json, finalize_plan_json,
    ingest_chunk_json, ingest_chunk_to_cache_json, scan_gallery_json, shrink_images_json,
};

const FALLBACK_PANIC_JSON: &str =
    r#"{"ok":false,"error":"fatal JNI boundary panic intercepted by chaff-ffi"}"#;

fn to_jstring_safe(env: &JNIEnv<'_>, payload: &str) -> jstring {
    if env.exception_check().unwrap_or(true) {
        return ptr::null_mut();
    }
    match env.new_string(payload) {
        Ok(jstr) => jstr.into_raw(),
        Err(_) if env.exception_check().unwrap_or(true) => ptr::null_mut(),
        Err(_) => env
            .new_string(FALLBACK_PANIC_JSON)
            .map_or(ptr::null_mut(), JString::into_raw),
    }
}

fn extract_input_json(env: &mut JNIEnv<'_>, input: &JString<'_>) -> Result<String, String> {
    if env.exception_check().unwrap_or(true) {
        return Err("pending Java exception".to_owned());
    }
    if input.is_null() {
        return Err("null request JString passed to ChaffNative".to_owned());
    }
    env.get_string(input)
        .map(Into::into)
        .map_err(|e| format!("failed to decode JNI request string: {e}"))
}

fn error_json(message: &str) -> String {
    serde_json::to_string(&crate::contract::FfiResponse::<()> {
        ok: false,
        data: None,
        error: Some(message.to_owned()),
    })
    .unwrap_or_else(|_| FALLBACK_PANIC_JSON.to_owned())
}

/// Kotlin: `external fun nativeVersion(): String`
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_chaff_app_nativebridge_ChaffNative_nativeVersion<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jstring {
    let json = match catch_unwind(AssertUnwindSafe(chaff_version_json)) {
        Ok(res) => res,
        Err(_) => FALLBACK_PANIC_JSON.to_owned(),
    };
    to_jstring_safe(&env, &json)
}

/// Kotlin: `external fun nativeScanGallery(requestJson: String): String`
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_chaff_app_nativebridge_ChaffNative_nativeScanGallery<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    request_json: JString<'local>,
) -> jstring {
    let json = match catch_unwind(AssertUnwindSafe(|| match extract_input_json(
        &mut env,
        &request_json,
    ) {
        Ok(req) => scan_gallery_json(&req),
        Err(msg) => error_json(&msg),
    })) {
        Ok(res) => res,
        Err(_) => FALLBACK_PANIC_JSON.to_owned(),
    };
    to_jstring_safe(&env, &json)
}

/// Kotlin: `external fun nativeIngestChunk(requestJson: String): String`
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_chaff_app_nativebridge_ChaffNative_nativeIngestChunk<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    request_json: JString<'local>,
) -> jstring {
    let json = match catch_unwind(AssertUnwindSafe(|| match extract_input_json(
        &mut env,
        &request_json,
    ) {
        Ok(req) => ingest_chunk_json(&req),
        Err(msg) => error_json(&msg),
    })) {
        Ok(res) => res,
        Err(_) => FALLBACK_PANIC_JSON.to_owned(),
    };
    to_jstring_safe(&env, &json)
}

/// Kotlin: `external fun nativeFinalizePlan(requestJson: String): String`
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_chaff_app_nativebridge_ChaffNative_nativeFinalizePlan<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    request_json: JString<'local>,
) -> jstring {
    let json = match catch_unwind(AssertUnwindSafe(|| match extract_input_json(
        &mut env,
        &request_json,
    ) {
        Ok(req) => finalize_plan_json(&req),
        Err(msg) => error_json(&msg),
    })) {
        Ok(res) => res,
        Err(_) => FALLBACK_PANIC_JSON.to_owned(),
    };
    to_jstring_safe(&env, &json)
}

/// Kotlin: `external fun nativeDiffCache(cachePath: String, entriesJson: String): String`
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_chaff_app_nativebridge_ChaffNative_nativeDiffCache<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    cache_path: JString<'local>,
    entries_json: JString<'local>,
) -> jstring {
    let json = match catch_unwind(AssertUnwindSafe(|| {
        match (
            extract_input_json(&mut env, &cache_path),
            extract_input_json(&mut env, &entries_json),
        ) {
            (Ok(path), Ok(entries)) => diff_cache_json(&path, &entries),
            (Err(msg), _) | (_, Err(msg)) => error_json(&msg),
        }
    })) {
        Ok(res) => res,
        Err(_) => FALLBACK_PANIC_JSON.to_owned(),
    };
    to_jstring_safe(&env, &json)
}

/// Kotlin: `external fun nativeIngestChunkToCache(cachePath: String, chunkJson: String): String`
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_chaff_app_nativebridge_ChaffNative_nativeIngestChunkToCache<
    'local,
>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    cache_path: JString<'local>,
    chunk_json: JString<'local>,
) -> jstring {
    let json = match catch_unwind(AssertUnwindSafe(|| {
        match (
            extract_input_json(&mut env, &cache_path),
            extract_input_json(&mut env, &chunk_json),
        ) {
            (Ok(path), Ok(chunk)) => ingest_chunk_to_cache_json(&path, &chunk),
            (Err(msg), _) | (_, Err(msg)) => error_json(&msg),
        }
    })) {
        Ok(res) => res,
        Err(_) => FALLBACK_PANIC_JSON.to_owned(),
    };
    to_jstring_safe(&env, &json)
}

/// Kotlin: `external fun nativeFinalizeFromCache(cachePath: String, activeEntriesJson: String, optionsJson: String): String`
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_chaff_app_nativebridge_ChaffNative_nativeFinalizeFromCache<
    'local,
>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    cache_path: JString<'local>,
    active_entries_json: JString<'local>,
    options_json: JString<'local>,
) -> jstring {
    let json = match catch_unwind(AssertUnwindSafe(|| {
        match (
            extract_input_json(&mut env, &cache_path),
            extract_input_json(&mut env, &active_entries_json),
            extract_input_json(&mut env, &options_json),
        ) {
            (Ok(path), Ok(entries), Ok(opts)) => finalize_from_cache_json(&path, &entries, &opts),
            (Err(msg), _, _) | (_, Err(msg), _) | (_, _, Err(msg)) => error_json(&msg),
        }
    })) {
        Ok(res) => res,
        Err(_) => FALLBACK_PANIC_JSON.to_owned(),
    };
    to_jstring_safe(&env, &json)
}

/// Kotlin: `external fun nativeShrinkImages(requestJson: String): String`
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_chaff_app_nativebridge_ChaffNative_nativeShrinkImages<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    request_json: JString<'local>,
) -> jstring {
    let json = match catch_unwind(AssertUnwindSafe(|| match extract_input_json(
        &mut env,
        &request_json,
    ) {
        Ok(req) => shrink_images_json(&req),
        Err(msg) => error_json(&msg),
    })) {
        Ok(res) => res,
        Err(_) => FALLBACK_PANIC_JSON.to_owned(),
    };
    to_jstring_safe(&env, &json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jni::sys::{self, JNINativeInterface_};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn wave2_android_build_supports_unwinding() {
        let manifest = include_str!("../../../Cargo.toml");
        let profile = manifest
            .split("[profile.release-android]")
            .nth(1)
            .unwrap_or_default();
        assert!(
            profile.contains("inherits = \"release\"") && profile.contains("panic = \"unwind\"")
        );
        let script = include_str!("../../../scripts/build-android-rust.ps1");
        assert!(script.contains("--profile release-android"));
        assert!(script.contains(r"release-android\libchaff_ffi.so"));
    }

    #[test]
    fn wave2_pending_exception_disallows_fallback_allocation() {
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "system" fn allocate(
            _: *mut sys::JNIEnv,
            _: *const std::ffi::c_char,
        ) -> jstring {
            CALLS.fetch_add(1, Ordering::SeqCst);
            ptr::null_mut()
        }
        unsafe extern "system" fn pending(_: *mut sys::JNIEnv) -> sys::jboolean {
            (CALLS.load(Ordering::SeqCst) != 0).into()
        }
        // SAFETY: jni-sys 0.3 tables contain nullable function pointers and raw pointers.
        let mut table: JNINativeInterface_ = unsafe { std::mem::zeroed() };
        table.NewStringUTF = Some(allocate);
        table.ExceptionCheck = Some(pending);
        let mut raw = &table as *const _;
        // SAFETY: the table and both callbacks outlive this thread-local mock environment.
        let env = unsafe { JNIEnv::from_raw(&mut raw) }.unwrap();
        assert!(to_jstring_safe(&env, "result").is_null());
        assert!(to_jstring_safe(&env, "already pending").is_null());
        assert_eq!(CALLS.load(Ordering::SeqCst), 1);
    }
}
