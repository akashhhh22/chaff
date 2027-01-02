$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$SdkDir = if ($env:ANDROID_HOME) {
    $env:ANDROID_HOME
} elseif ($env:ANDROID_SDK_ROOT) {
    $env:ANDROID_SDK_ROOT
} else {
    Join-Path $env:LOCALAPPDATA "Android\Sdk"
}

function Find-Arm64Clang([string]$BaseSdk) {
    $NdkRoot = Join-Path $BaseSdk "ndk"
    if (-not (Test-Path $NdkRoot)) {
        return $null
    }
    $NdkVersions = Get-ChildItem -Path $NdkRoot -Directory | Sort-Object Name -Descending
    foreach ($VerDir in $NdkVersions) {
        $BinDir = Join-Path $VerDir.FullName "toolchains\llvm\prebuilt\windows-x86_64\bin"
        if (-not (Test-Path $BinDir)) {
            continue
        }
        $Preferred = Join-Path $BinDir "aarch64-linux-android28-clang.cmd"
        if (Test-Path $Preferred) {
            return $Preferred
        }
        foreach ($Api in 29, 28, 27, 26, 24, 21) {
            $Candidate = Join-Path $BinDir "aarch64-linux-android$Api-clang.cmd"
            if (Test-Path $Candidate) {
                return $Candidate
            }
        }
    }
    return $null
}

$Linker = Find-Arm64Clang -BaseSdk $SdkDir
if (-not $Linker) {
    $Gradlew = Join-Path $RepoRoot "android\gradlew.bat"
    if (Test-Path $Gradlew) {
        Write-Host "NDK not yet unpacked under $SdkDir\ndk; provisioning pinned NDK via Gradle..."
        & $Gradlew -p (Join-Path $RepoRoot "android") ensureNdk --no-daemon
        if ($LASTEXITCODE -ne 0) {
            throw "Gradle ensureNdk failed with exit code $LASTEXITCODE"
        }
        $Linker = Find-Arm64Clang -BaseSdk $SdkDir
    }
}

if (-not $Linker) {
    throw "Could not locate aarch64-linux-android(<=29)-clang.cmd under $SdkDir\ndk"
}

$BinDir = Split-Path -Parent $Linker
$StripExe = Join-Path $BinDir "llvm-strip.exe"
$ArExe = Join-Path $BinDir "llvm-ar.exe"

Write-Host "Using Android ARM64 NDK linker: $Linker"
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $Linker
$env:CC_aarch64_linux_android = $Linker
if (Test-Path $ArExe) {
    $env:AR_aarch64_linux_android = $ArExe
}
if (Test-Path $StripExe) {
    $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_STRIP = $StripExe
}
# 16 KB ELF page alignment for Android 15+ (API 35) compatibility
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS = "-C link-arg=-Wl,-z,max-page-size=16384"

Push-Location $RepoRoot
try {
    & cargo +stable-x86_64-pc-windows-gnu build -p chaff-ffi --target aarch64-linux-android --profile release-android
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build for aarch64-linux-android failed with exit code $LASTEXITCODE"
    }

    $BuiltSo = Join-Path $RepoRoot "target\aarch64-linux-android\release-android\libchaff_ffi.so"
    if (-not (Test-Path $BuiltSo)) {
        throw "Expected shared library missing at $BuiltSo"
    }
    if (Test-Path $StripExe) {
        & $StripExe --strip-unneeded $BuiltSo
    }

    $DestDir = Join-Path $RepoRoot "android\app\src\main\jniLibs\arm64-v8a"
    New-Item -ItemType Directory -Force -Path $DestDir | Out-Null
    $DestSo = Join-Path $DestDir "libchaff_ffi.so"
    Copy-Item -Path $BuiltSo -Destination $DestSo -Force

    $Bytes = (Get-Item $BuiltSo).Length
    $MiB = [math]::Round($Bytes / 1MB, 2)
    Write-Host ("Built & copied libchaff_ffi.so: {0:N0} bytes ({1} MiB) -> {2}" -f $Bytes, $MiB, $DestSo)
} finally {
    Pop-Location
}
