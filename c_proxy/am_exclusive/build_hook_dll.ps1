param(
    [string]$OutPath = (Join-Path (Split-Path $PSScriptRoot -Parent) "am_exclusive_hook.dll"),
    [string]$ObjDir = (Join-Path $env:TEMP "am_light_am_exclusive_hook_obj")
)

$ErrorActionPreference = "Stop"

$srcDir = Join-Path $PSScriptRoot "src"
$mhDir = Join-Path $PSScriptRoot "third_party\minhook-1.3.4"
$spscInc = Join-Path $PSScriptRoot "third_party\rigtorp-SPSCQueue\include"

if (Test-Path -LiteralPath $ObjDir) {
    Remove-Item -LiteralPath $ObjDir -Recurse -Force
}
New-Item -ItemType Directory -Path $ObjDir -Force | Out-Null

$objs = @()

$cSources = @(
    (Join-Path $mhDir "src\buffer.c"),
    (Join-Path $mhDir "src\hook.c"),
    (Join-Path $mhDir "src\trampoline.c"),
    (Join-Path $mhDir "src\hde\hde64.c")
)

foreach ($f in $cSources) {
    $name = [IO.Path]::GetFileNameWithoutExtension($f)
    $o = Join-Path $ObjDir "mh_$name.o"
    & gcc -Os -DNDEBUG -ffunction-sections -fdata-sections -I (Join-Path $mhDir "include") -c $f -o $o
    if ($LASTEXITCODE -ne 0) { throw "gcc failed on $f" }
    $objs += $o
}

$cppSources = @(
    (Join-Path $srcDir "IpcTransport.cpp"),
    (Join-Path $srcDir "audio_v2\AudioCoreCoordinator.cpp"),
    (Join-Path $srcDir "audio_v2\ResampledPcmSource.cpp"),
    (Join-Path $srcDir "audio_v2\WasapiExclusiveSink.cpp"),
    (Join-Path $srcDir "audio_v2\NativeRenderGateProxy.cpp"),
    (Join-Path $srcDir "audio_v2\AudioCoreRuntime.cpp"),
    (Join-Path $srcDir "LosslessQualityLock.cpp"),
    (Join-Path $srcDir "HookDll.cpp")
)

foreach ($f in $cppSources) {
    $name = [IO.Path]::GetFileNameWithoutExtension($f)
    $o = Join-Path $ObjDir "$name.o"
    & g++ -std=c++20 -Os -fno-rtti -DNDEBUG -ffunction-sections -fdata-sections -Wno-interference-size `
        -D_WIN32_WINNT=0x0A00 -DNTDDI_VERSION=0x0A000000 `
        -DUNICODE -D_UNICODE -DWIN32_LEAN_AND_MEAN -DNOMINMAX `
        -I $srcDir -I $spscInc -I (Join-Path $mhDir "include") `
        -c $f -o $o
    if ($LASTEXITCODE -ne 0) { throw "g++ failed on $f" }
    $objs += $o
}

$outDir = Split-Path -Parent $OutPath
if ($outDir -and -not (Test-Path -LiteralPath $outDir)) {
    New-Item -ItemType Directory -Path $outDir -Force | Out-Null
}

& g++ -shared -static -s -o $OutPath @objs "-Wl,--gc-sections" "-Wl,--exclude-all-symbols" -lole32 -luuid -ladvapi32 -lavrt -lksuser
if ($LASTEXITCODE -ne 0) { throw "g++ link failed" }

# Verify zero non-system MinGW runtime DLL dependencies
$imports = (& objdump -p $OutPath | Select-String "DLL Name:" | ForEach-Object { $_.Line.Trim() })
$allowed = @("ADVAPI32.dll", "AVRT.dll", "KERNEL32.dll", "msvcrt.dll", "ole32.dll", "ucrtbase.dll")
foreach ($imp in $imports) {
    $dll = ($imp -replace '^DLL Name:\s*', '').Trim()
    if ($allowed -notcontains $dll) {
        throw "Unexpected non-system DLL import in am_exclusive_hook.dll: $dll"
    }
}

$info = Get-Item -LiteralPath $OutPath
$hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $OutPath).Hash
Write-Output ("BUILT_OK=" + $info.FullName + " SIZE=" + $info.Length + " SHA256=" + $hash)
Write-Output ("IMPORTS=" + ($imports -join "; "))

Remove-Item -LiteralPath $ObjDir -Recurse -Force -ErrorAction SilentlyContinue
