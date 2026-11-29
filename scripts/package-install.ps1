param(
    [string]$RuntimeDirectory,
    [string]$OutputDirectory,
    [string]$Compiler,
    [switch]$PortableOnly
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if (!$RuntimeDirectory) { $RuntimeDirectory = Join-Path $root 'dist/runtime' }
if (!$OutputDirectory) { $OutputDirectory = Join-Path $root 'dist' }
$RuntimeDirectory = (Resolve-Path -LiteralPath $RuntimeDirectory).Path
$OutputDirectory = [IO.Path]::GetFullPath($OutputDirectory)

$app = Join-Path $RuntimeDirectory 'NowSub.exe'
$version = (Get-Item -LiteralPath $app).VersionInfo.ProductVersion
if ($version -notmatch '^\d+\.\d+\.\d+$') {
    throw "Unexpected NowSub executable product version: $version"
}
$files = [ordered]@{
    'nowsub.exe' = $app
    'nowsub-core.exe' = Join-Path $RuntimeDirectory 'nowsub-core.exe'
    'modules/device.in.nowsub' = Join-Path $RuntimeDirectory 'modules/device.in.nowsub'
    'modules/pcm.in.nowsub' = Join-Path $RuntimeDirectory 'modules/pcm.in.nowsub'
    'modules/sensevoice.asr.nowsub' = Join-Path $RuntimeDirectory 'modules/sensevoice.asr.nowsub'
    'LICENSE' = Join-Path $root 'LICENSE'
    'NOTICE' = Join-Path $root 'NOTICE'
    'THIRD-PARTY.md' = Join-Path $root 'THIRD-PARTY.md'
    'licenses/spout2.txt' = Join-Path $root 'desktop/native/vendor/spout2/LICENSE'
    'licenses/spout2-angle.txt' = Join-Path $root 'desktop/native/vendor/spout2/LICENSE-ANGLE'
}
foreach ($file in Get-ChildItem -LiteralPath (Join-Path $RuntimeDirectory 'modules') -File) {
    if ($file.Name -match '^[a-z0-9][a-z0-9_-]*\.(in|asr|tr)\.nowsub$') {
        $files['modules/' + $file.Name] = $file.FullName
    }
}
if ($files.Contains('modules/aud-io.in.nowsub')) {
    $files['licenses/aud-io.txt'] = Join-Path $root 'inputs/aud-io/vendor/LICENSE'
}
foreach ($file in @('onnxruntime.dll', 'onnxruntime_providers_shared.dll')) {
    foreach ($relative in @($file, ('modules/' + $file))) {
        $source = Join-Path $RuntimeDirectory $relative
        if (Test-Path -LiteralPath $source -PathType Leaf) { $files[$relative] = $source }
    }
}
$translation = 'components/translation'
$translationSources = "$translation/sources.json"
$catalog = Join-Path $RuntimeDirectory $translationSources
if (Test-Path -LiteralPath $catalog -PathType Leaf) { $files[$translationSources] = $catalog }
$translator = "$translation/local.tr.nowsub"
$translatorSource = Join-Path $RuntimeDirectory $translator
if (Test-Path -LiteralPath $translatorSource -PathType Leaf) {
    $files[$translator] = $translatorSource
}
foreach ($direction in @('zh-ja', 'ja-zh')) {
    $relative = "$translation/$direction/$direction-onnx.exe"
    $program = Join-Path $RuntimeDirectory $relative
    if (Test-Path -LiteralPath $program -PathType Leaf) { $files[$relative] = $program }
}
if (Test-Path -LiteralPath (Join-Path $RuntimeDirectory "$translation/bergamot") -PathType Container) {
    foreach ($name in @('bergamot.dll', 'nowsub-translate-bergamot.exe')) {
        $relative = "$translation/bergamot/$name"
        $files[$relative] = Join-Path $RuntimeDirectory $relative
    }
}
foreach ($source in $files.Values) {
    if (!(Test-Path -LiteralPath $source -PathType Leaf)) { throw "Missing runtime file: $source" }
}

if (!$PortableOnly) {
    if (!$Compiler) {
        $Compiler = (Get-Command ISCC.exe -CommandType Application -ErrorAction SilentlyContinue).Source
        if (!$Compiler) { $Compiler = Join-Path $env:LOCALAPPDATA 'Programs/Inno Setup 6/ISCC.exe' }
    }
    $Compiler = (Resolve-Path -LiteralPath $Compiler).Path
}

$guard = [Threading.Mutex]::new($false, 'Global\Utae.StreamingBuild.Single')
$held = $false
$process = Get-Process -Id $PID
$priority = $process.PriorityClass
$work = Join-Path $root ('build/installer/' + [guid]::NewGuid().ToString('N'))
$payload = Join-Path $work 'payload'
$payloadDirectories = @($payload) + @(foreach ($relative in $files.Keys) {
    $parent = Split-Path -Parent $relative
    while ($parent) {
        Join-Path $payload $parent
        $parent = Split-Path -Parent $parent
    }
}) | Sort-Object -Unique
$baseName = "NowSub-v$version"
$zipName = "$baseName-portable.zip"
$setupName = "$baseName-setup.exe"
$zipPath = Join-Path $work $zipName
$setupPath = Join-Path $work $setupName

try {
    try { $held = $guard.WaitOne(0) } catch [Threading.AbandonedMutexException] { $held = $true }
    if (!$held -or (Get-Process cargo,rustc,cl,link,cmake,MSBuild,dotnet,ISCC -ErrorAction SilentlyContinue)) {
        throw 'Another build is running'
    }
    $process.PriorityClass = 'BelowNormal'
    New-Item -ItemType Directory -Force -Path $work | Out-Null

    if (!$PortableOnly) {
        foreach ($directory in $payloadDirectories) {
            New-Item -ItemType Directory -Force -Path $directory | Out-Null
        }
        foreach ($entry in $files.GetEnumerator()) {
            Copy-Item -LiteralPath $entry.Value -Destination (Join-Path $payload $entry.Key)
        }
        $setupScript = Join-Path $root 'installer/nowsub.iss'
        & $Compiler '/Qp' "/DVersion=$version" "/DPayloadDir=$payload" "/DOutputDir=$work" $setupScript
        if ($LASTEXITCODE -or !(Test-Path -LiteralPath $setupPath -PathType Leaf)) {
            throw 'NowSub installer build failed'
        }
    }

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::Open($zipPath, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($entry in $files.GetEnumerator()) {
            $name = if ($entry.Key -eq 'nowsub.exe') { "$baseName-portable.exe" } else { $entry.Key }
            $compression = if ($entry.Key -eq 'nowsub.exe') {
                [IO.Compression.CompressionLevel]::NoCompression
            } else {
                [IO.Compression.CompressionLevel]::Fastest
            }
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $entry.Value, $name, $compression)
        }
    } finally { $zip.Dispose() }

    New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
    $products = if ($PortableOnly) { @($zipName) } else { @($setupName, $zipName) }
    foreach ($name in $products) {
        $destination = Join-Path $OutputDirectory $name
        Move-Item -LiteralPath (Join-Path $work $name) -Destination $destination -Force
        Get-Item -LiteralPath $destination
    }
} finally {
    $process.PriorityClass = $priority
    if ($held) { $guard.ReleaseMutex() }
    $guard.Dispose()
    foreach ($relative in $files.Keys) {
        $stagedFile = Join-Path $payload $relative
        if (Test-Path -LiteralPath $stagedFile -PathType Leaf) { Remove-Item -LiteralPath $stagedFile }
    }
    foreach ($artifact in @($setupPath, $zipPath)) {
        if (Test-Path -LiteralPath $artifact -PathType Leaf) { Remove-Item -LiteralPath $artifact }
    }
    $directories = @($work) + @($payloadDirectories) | Sort-Object Length -Descending
    foreach ($directory in $directories) {
        if (Test-Path -LiteralPath $directory -PathType Container) {
            [IO.Directory]::Delete($directory)
        }
    }
}
