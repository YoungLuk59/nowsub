param([switch]$Fx, [switch]$Volcengine, [switch]$Test, [string]$Models, [string]$TargetDirectory,
    [string]$RuntimeDirectory, [string]$ZhJaRuntime, [string]$JaZhRuntime, [string]$YueZhRuntime, [string]$TranslationSources)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$runtime = if ($RuntimeDirectory) { [IO.Path]::GetFullPath($RuntimeDirectory) } else { Join-Path $root 'dist/runtime' }
$modules = Join-Path $runtime 'modules'
$build = Join-Path $root 'build'
if (!$TargetDirectory) { $TargetDirectory = Join-Path $root 'target' }
$TargetDirectory = [IO.Path]::GetFullPath($TargetDirectory)

$guard = [Threading.Mutex]::new($false, 'Global\Utae.StreamingBuild.Single')
$process = Get-Process -Id $PID
$priority = $process.PriorityClass
$reuse = $env:MSBUILDDISABLENODEREUSE
$held = $false
Push-Location $root
try {
    try { $held = $guard.WaitOne(0) } catch [Threading.AbandonedMutexException] { $held = $true }
    if (!$held -or (Get-Process cargo,rustc,cl,link,cmake,MSBuild -ErrorAction SilentlyContinue)) { throw 'Another build is running' }
    $process.PriorityClass = 'BelowNormal'
    $env:MSBUILDDISABLENODEREUSE = '1'
    New-Item -ItemType Directory -Force $modules | Out-Null
    & cargo build --locked --workspace --release --jobs 1 --target-dir $TargetDirectory
    if ($LASTEXITCODE) { throw 'Rust build failed' }
    if ($Test) {
        & cargo test --locked --workspace --release --jobs 1 --target-dir $TargetDirectory -- --test-threads=1
        if ($LASTEXITCODE) { throw 'Rust tests failed' }
    }
    $rust = Join-Path $TargetDirectory 'release'
    Copy-Item -LiteralPath (Join-Path $rust 'nowsub-core.exe') -Destination $runtime
    Copy-Item -LiteralPath (Join-Path $rust 'nowsub_input_device.dll') -Destination (Join-Path $modules 'device.in.nowsub')
    Copy-Item -LiteralPath (Join-Path $rust 'nowsub_input_pcm.dll') -Destination (Join-Path $modules 'pcm.in.nowsub')
    Copy-Item -LiteralPath (Join-Path $rust 'nowsub_asr_sensevoice.dll') -Destination (Join-Path $modules 'sensevoice.asr.nowsub')
    $translation = Join-Path $runtime 'components/translation'
    New-Item -ItemType Directory -Force $translation | Out-Null
    Copy-Item -LiteralPath (Join-Path $rust 'nowsub_translate_local.dll') -Destination (Join-Path $translation 'local.tr.nowsub')
    if ($TranslationSources) {
        Copy-Item -LiteralPath $TranslationSources -Destination (Join-Path $translation 'sources.json')
    }
    $providerRoots = @{ 'zh-ja' = $ZhJaRuntime; 'ja-zh' = $JaZhRuntime; 'yue-zh' = $YueZhRuntime }
    foreach ($provider in $providerRoots.Keys) {
        if (!$providerRoots[$provider]) { continue }
        $destination = Join-Path $translation $provider
        New-Item -ItemType Directory -Force $destination | Out-Null
        Get-ChildItem -LiteralPath $providerRoots[$provider] -File | Where-Object Extension -In @('.exe', '.dll') |
            ForEach-Object { Copy-Item -LiteralPath $_.FullName -Destination $destination }
    }

    $project = (Get-ChildItem -LiteralPath 'desktop' -Filter '*.csproj').FullName
    & dotnet publish $project -c Release -r win-x64 --self-contained true --disable-build-servers --artifacts-path (Join-Path $build 'desktop') `
        -o $runtime -m:1 -p:BuildInParallel=false -p:UseSharedCompilation=false -p:PublishSingleFile=true `
        -p:IncludeNativeLibrariesForSelfExtract=true -p:EnableCompressionInSingleFile=true
    if ($LASTEXITCODE) { throw 'Desktop build failed' }
    if ($Test) {
        $log = Join-Path $build 'desktop-self-test.txt'
        $testProcess = Start-Process -FilePath (Join-Path $runtime 'NowSub.exe') -ArgumentList @('--self-test', ('"' + $log + '"')) -WindowStyle Hidden -Wait -PassThru
        Get-Content -LiteralPath $log -Encoding UTF8
        if ($testProcess.ExitCode) { throw 'Desktop self-test failed' }
    }

    if ($Fx) {
        $fxBuild = Join-Path $build 'audcore-fx'
        & cmake -S audcore-fx -B $fxBuild -A x64
        if ($LASTEXITCODE) { throw 'FX configuration failed' }
        & cmake --build $fxBuild --config Release --parallel 1 --target NowSubFx
        if ($LASTEXITCODE) { throw 'FX build failed' }
        Copy-Item -LiteralPath (Get-ChildItem (Join-Path $fxBuild 'Release') -Filter '*.fx.audcore').FullName -Destination (Join-Path $root 'dist')
    }

    if ($Volcengine) {
        Copy-Item -LiteralPath (Join-Path $rust 'nowsub_asr_volcengine.dll') -Destination (Join-Path $modules 'volcengine.asr.nowsub')
    }

    if ($Models) {
        $files = @{
            'sense-voice/model.int8.onnx' = 'c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51'
            'sense-voice/tokens.txt' = 'f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc'
            'silero_vad.onnx' = '9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6'
        }
        foreach ($relative in $files.Keys) {
            $source = Join-Path $Models $relative
            if ((Get-FileHash -LiteralPath $source).Hash -ne $files[$relative]) { throw "Model checksum mismatch: $relative" }
            $destination = Join-Path (Join-Path $runtime 'models') $relative
            New-Item -ItemType Directory -Force (Split-Path -Parent $destination) | Out-Null
            if (Test-Path -LiteralPath $destination) {
                if ((Get-FileHash -LiteralPath $destination).Hash -ne $files[$relative]) { throw "Existing model differs: $relative" }
            } else { Copy-Item -LiteralPath $source -Destination $destination }
        }
    }
    Write-Output $runtime
} finally {
    Pop-Location
    $process.PriorityClass = $priority
    $env:MSBUILDDISABLENODEREUSE = $reuse
    if ($held) { $guard.ReleaseMutex() }
    $guard.Dispose()
}
