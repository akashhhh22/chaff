//! Panic-safe JNI exports for Kotlin `com.chaff.app.nativebridge.ChaffNative` (`REQ-AND-003`, `REQ-AND-005`).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::jstring;

use crate::contract::{
    chaff_version_json, finalize_plan_json, ingest_chunk_json, scan_gallery_json,
    shrink_images_json,
};

const FALLBACK_PANIC_JSON: &str =
    r#"{"ok":false,"error":"fatal JNI boundary panic intercepted by chaff-ffi"}"#;

fn to_jstring_safe(env: &JNIEnv<'_>, payload: &str) -> jstring {
    match env.new_string(payload) {
        Ok(jstr) => jstr.into_raw(),
        Err(_) => env
            .new_string(FALLBACK_PANIC_JSON)
            .map_or(ptr::null_mut(), JString::into_raw),
    }
}

fn extract_input_json(env: &mut JNIEnv<'_>, input: &JString<'_>) -> Result<String, String> {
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
