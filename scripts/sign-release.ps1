param(
    [Parameter(Mandatory = $true)][string]$InstallerPath,
    [string]$PfxPath = "",
    [string]$Password = "",
    [string]$Thumbprint = "",
    [string]$TimestampUrl = "http://timestamp.digicert.com"
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path -LiteralPath $InstallerPath)) {
    throw "找不到安装包：$InstallerPath"
}
if (-not $PfxPath -and -not $Thumbprint) {
    throw "请提供 -PfxPath（PFX 证书文件）或 -Thumbprint（已安装证书指纹）之一。"
}

$signtool = (Get-Command signtool.exe -ErrorAction SilentlyContinue | Select-Object -First 1).Source
if (-not $signtool) {
    $kits = "C:\Program Files (x86)\Windows Kits\10\bin"
    $found = Get-ChildItem -LiteralPath $kits -Recurse -Filter signtool.exe -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -match '\\x64\\' } |
        Sort-Object FullName -Descending |
        Select-Object -First 1
    if ($found) { $signtool = $found.FullName }
}
if (-not $signtool) {
    throw "找不到 signtool.exe，请安装 Windows SDK（含签名工具）。"
}

$signArgs = @("sign", "/fd", "SHA256", "/tr", $TimestampUrl, "/td", "SHA256")
if ($Thumbprint) {
    $signArgs += @("/sha1", $Thumbprint)
} else {
    $signArgs += @("/f", $PfxPath)
    if ($Password) { $signArgs += @("/p", $Password) }
}
$signArgs += $InstallerPath

Write-Host "使用 $signtool 签名：$InstallerPath"
& $signtool @signArgs
if ($LASTEXITCODE -ne 0) { throw "签名失败（signtool 退出码 $LASTEXITCODE）" }

& $signtool verify /pa /v $InstallerPath
if ($LASTEXITCODE -ne 0) { throw "签名校验失败（signtool 退出码 $LASTEXITCODE）" }

$sig = Get-AuthenticodeSignature -LiteralPath $InstallerPath
Write-Host "签名状态：$($sig.Status)；签名者：$($sig.SignerCertificate.Subject)"