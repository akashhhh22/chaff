package com.chaff.app.nativebridge

/**
 * Ultra-lean JNI binding to `libchaff_ffi.so` (`crates/chaff-ffi/src/jni_bridge.rs`).
 *
 * Every method returns a panic-safe `FfiResponse<T>` JSON envelope (`REQ-AND-003`, `REQ-AND-005`, `REQ-AND-006`).
 */
object ChaffNative {
    init {
        System.loadLibrary("chaff_ffi")
    }

    @JvmStatic
    external fun nativeVersion(): String

    @JvmStatic
    external fun nativeScanGallery(requestJson: String): String

    @JvmStatic
    external fun nativeIngestChunk(requestJson: String): String

    @JvmStatic
    external fun nativeFinalizePlan(requestJson: String): String

    @JvmStatic
    external fun nativeDiffCache(cachePath: String, entriesJson: String): String

    @JvmStatic
    external fun nativeIngestChunkToCache(cachePath: String, chunkJson: String): String

    @JvmStatic
    external fun nativeFinalizeFromCache(
        cachePath: String,
        activeEntriesJson: String,
        optionsJson: String,
    ): String

    @JvmStatic
    external fun nativeShrinkImages(requestJson: String): String
}
