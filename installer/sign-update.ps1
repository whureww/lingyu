# PowerShell 7，首次构建前运行 -Initialize，仅公钥入库。私钥用当前 Windows 用户的 DPAPI 保护。
param([switch]$Initialize, [string]$Notes = '')
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$keyDir = Join-Path $PSScriptRoot 'signing'
$keyFile = Join-Path $keyDir 'publisher.dpapi'
$public = Join-Path $root 'src-tauri\src\update-public.bin'
$key = [Security.Cryptography.ECDsa]::Create([Security.Cryptography.ECCurve+NamedCurves]::nistP256)
function Get-PublisherBytes {
    $params = $key.ExportParameters($false)
    return [byte[]](@(4) + $params.Q.X + $params.Q.Y)
}
try {
    if ($Initialize) {
        if ((Test-Path -LiteralPath $public) -or (Test-Path -LiteralPath $keyFile)) {
            throw '已存在更新签名密钥，禁止自动覆盖。'
        }
        $null = New-Item -ItemType Directory -Path $keyDir -Force
        $bytes = $key.ExportPkcs8PrivateKey()
        try {
            [IO.File]::WriteAllBytes($keyFile, [Security.Cryptography.ProtectedData]::Protect($bytes,$null,'CurrentUser'))
        } finally { [Array]::Clear($bytes,0,$bytes.Length) }
        [IO.File]::WriteAllBytes($public,(Get-PublisherBytes))
        Write-Output '发布公钥已生成。请保护本机 Windows 用户和 installer\signing 目录。'
        return
    }
    $bytes = [Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($keyFile),$null,'CurrentUser')
    try {
        $read = 0
        $key.ImportPkcs8PrivateKey($bytes,[ref]$read)
    } finally { [Array]::Clear($bytes,0,$bytes.Length) }
    if ([Convert]::ToHexString((Get-PublisherBytes)) -cne [Convert]::ToHexString([IO.File]::ReadAllBytes($public))) { throw '发布公钥不匹配' }
    $version = (Get-Content -LiteralPath (Join-Path $root 'package.json') -Encoding UTF8 -Raw | ConvertFrom-Json).version
    if ($version -notmatch '^(0|[1-9]\d*)\.(10|\d)\.(10|\d)$') { throw '无效版本号' }
    $package = Get-Item -LiteralPath (Join-Path $PSScriptRoot "output\LingYu-$version-standard-setup.exe")
    if ($package.VersionInfo.FileVersion.Trim() -ne "$version.0" -or $package.VersionInfo.FileDescription -notlike '*标准版*') { throw '请先构建对应的标准版' }
    $manifest = [ordered]@{
        version = $version
        size = $package.Length
        sha256 = (Get-FileHash -LiteralPath $package.FullName -Algorithm SHA256).Hash
        notes = $Notes.Trim()
    }
    $message = @('LingYu-windows-x64-standard-v1',$version,$manifest.size,$manifest.sha256,$manifest.notes) -join [char]10
    $payload = [Text.Encoding]::UTF8.GetBytes($message)
    $sig = $key.SignData($payload,[Security.Cryptography.HashAlgorithmName]::SHA256,[Security.Cryptography.DSASignatureFormat]::IeeeP1363FixedFieldConcatenation)
    $manifest.signature = [Convert]::ToHexString($sig)
    $json = $manifest | ConvertTo-Json -Depth 3
    [IO.File]::WriteAllText((Join-Path $PSScriptRoot 'output\latest.json'),$json,[Text.UTF8Encoding]::new($false))
    Write-Output "标准版更新清单已签名 v$version"
} finally { $key.Dispose() }
