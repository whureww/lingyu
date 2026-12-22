# Stage a private x64 WebView2 runtime. No download or machine configuration.
param([string] $RuntimeDir)
$ErrorActionPreference = 'Stop'

if (-not $RuntimeDir) {
    $key = 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
    $pv = [version](Get-ItemPropertyValue -LiteralPath $key -Name pv)
    $RuntimeDir = Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) "Microsoft\EdgeWebView\Application\$pv"
}
$RuntimeDir = (Resolve-Path -LiteralPath $RuntimeDir).Path
$exe = Get-Item -LiteralPath (Join-Path $RuntimeDir 'msedgewebview2.exe')
$version = [version]$exe.VersionInfo.FileVersion
if ($version.Major -lt 111) { throw 'WebView2 111 or newer is required by the Vite build target.' }

$stage = Join-Path $PSScriptRoot "runtime\$version"
$marker = Join-Path $PSScriptRoot 'runtime\use-local'
if (Test-Path -LiteralPath $marker) { Remove-Item -LiteralPath $marker }

# Keep only runtime binaries and static resources. Do not copy the updater,
# system installer, browser profile, shortcuts, cached updates or recovery links.
$patterns = @(
    'msedgewebview2.exe', 'msedgewebview2.exe.sig', 'msedge.dll.sig',
    'notification_helper.exe', 'identity_helper.exe', '*.dll', '*.manifest',
    'icudtl.dat', 'msedge_*.pak', 'resources.pak', 'v8_context_snapshot.bin',
    'vk_swiftshader_icd.json', 'EBWebView\x64\EmbeddedBrowserWebView.dll',
    'Locales\*.pak', 'Locales\*.info', 'MEIPreload\*', 'Trust Protection Lists\*'
)
foreach ($pattern in $patterns) {
    $folder = Split-Path -Parent $pattern
    $source = Join-Path $RuntimeDir $folder
    if (!(Test-Path -LiteralPath $source)) { continue }
    $dest = Join-Path $stage $folder
    $null = New-Item -ItemType Directory -Path $dest -Force
    foreach ($file in Get-ChildItem -LiteralPath $source -File -Filter (Split-Path -Leaf $pattern)) {
        $target = Join-Path $dest $file.Name
        Copy-Item -LiteralPath $file.FullName -Destination $target -Force
        if ($file.Extension -in '.dll', '.exe') {
            $signature = Get-AuthenticodeSignature -LiteralPath $target
            if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch '(^|, )O=Microsoft Corporation(,|$)') {
                throw "Microsoft signature check failed: $target"
            }
        }
    }
}
foreach ($name in 'msedgewebview2.exe','msedge.dll','msedge_elf.dll','EBWebView\x64\EmbeddedBrowserWebView.dll','icudtl.dat','resources.pak','Locales\zh-CN.pak','Locales\en-US.pak') {
    if (!(Test-Path -LiteralPath (Join-Path $stage $name) -PathType Leaf)) { throw "Missing WebView2 component: $name" }
}
foreach ($name in 'msedgewebview2.exe','msedge.dll','EBWebView\x64\EmbeddedBrowserWebView.dll') {
    $file = Get-Item -LiteralPath (Join-Path $stage $name)
    if ([version]$file.VersionInfo.FileVersion -ne $version) { throw "Mixed runtime versions: $name" }
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($file.FullName))
    try {
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadUInt32() + 4
        if ($reader.ReadUInt16() -ne 0x8664) { throw "Expected x64: $name" }
    } finally { $reader.Dispose() }
}
Set-Content -LiteralPath $marker -Value "$version" -Encoding ASCII -NoNewline
Write-Output "WebView2 x64 $version prepared in $stage"
