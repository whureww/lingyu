param([string] $Compiler = "$env:ProgramFiles\Inno Setup 7\ISCC.exe")
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$script = Join-Path $PSScriptRoot 'installer.iss'
$bootstrap = Join-Path $PSScriptRoot 'MicrosoftEdgeWebview2Setup.exe'
$signature = Get-AuthenticodeSignature -LiteralPath $bootstrap
if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch '(^|, )O=Microsoft Corporation(,|$)') {
    throw 'WebView2 引导程序签名无效'
}
$digest = (Get-FileHash -LiteralPath $bootstrap -Algorithm SHA256).Hash
if (-not (Get-Content -LiteralPath $script -Raw -Encoding UTF8).Contains('#define BootstrapperHash "' + $digest + '"')) {
    throw '请核对引导程序版本并更新 BootstrapperHash'
}
& node (Join-Path $PSScriptRoot 'version.mjs') --check
if ($LASTEXITCODE) { throw '版本不一致' }
$version = (Get-Content -LiteralPath (Join-Path $root 'package.json') -Encoding UTF8 -Raw | ConvertFrom-Json).version
foreach ($edition in 'standard','full') {
    $options = @('/Qp')
    $suffix = ''
    if ($edition -eq 'standard') {
        $options += '/DStandard'
        $suffix = '-standard'
    }
    & $Compiler @options $script
    if ($LASTEXITCODE) { throw "$edition 编译失败" }
    $file = Get-Item -LiteralPath (Join-Path $PSScriptRoot "output\LingYu-$version$suffix-setup.exe")
    if ($file.VersionInfo.FileVersion.Trim() -ne "$version.0") { throw '安装程序版本不正确' }
    [PSCustomObject]@{
        File = $file.Name
        Bytes = $file.Length
        SHA256 = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
    } | Format-List
}
