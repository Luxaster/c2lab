#Requires -Version 7.0
<#
.SYNOPSIS
    c2Lab 一键构建脚本。

.DESCRIPTION
    顺序固定为「Rust 核心 → C# 前端」，因为 csproj 在编译期就要把 c2lab_core.dll
    拷进输出目录，反过来则会出现 DllNotFoundException。

.EXAMPLE
    .\build.ps1                 # Debug 构建，产物在 src\c2Lab.App\bin\Debug\...
    .\build.ps1 -Release        # Release 构建
    .\build.ps1 -Publish        # 自包含发布到 dist\c2Lab
    .\build.ps1 -Test           # 追加跑 cargo test
#>
[CmdletBinding()]
param(
    [switch]$Release,
    [switch]$Publish,
    [switch]$Test,
    [switch]$SkipRust
)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$configuration = if ($Release -or $Publish) { 'Release' } else { 'Debug' }
$cargoProfile = if ($configuration -eq 'Release') { '--release' } else { $null }
$appProject = Join-Path $root 'src\c2Lab.App\c2Lab.App.csproj'
$coreCrate = Join-Path $root 'crates\core\Cargo.toml'

function Write-Step([string]$text) {
    Write-Host "`n=== $text ===" -ForegroundColor Cyan
}

function Assert-LastExit([string]$what) {
    if ($LASTEXITCODE -ne 0) {
        throw "$what 失败（exit $LASTEXITCODE）"
    }
}

# ---------- 1. Rust 核心 ----------
if (-not $SkipRust) {
    Write-Step "构建 Rust 核心（$configuration）"
    $cargoArgs = @('build', '--manifest-path', $coreCrate)
    if ($cargoProfile) { $cargoArgs += $cargoProfile }
    & cargo @cargoArgs
    Assert-LastExit 'cargo build'

    if ($Test) {
        Write-Step '运行 Rust 单元测试'
        & cargo test --manifest-path $coreCrate
        Assert-LastExit 'cargo test'
    }
}

$dll = Join-Path $root "crates\core\target\$($configuration.ToLower())\c2lab_core.dll"
if (-not (Test-Path -LiteralPath $dll)) {
    throw "找不到 $dll，请先构建 Rust 核心（不要加 -SkipRust）"
}
Write-Host "核心 DLL: $dll ($([math]::Round((Get-Item -LiteralPath $dll).Length / 1MB, 2)) MB)"

# ---------- 2. C# 前端 ----------
if ($Publish) {
    Write-Step '发布自包含应用'
    $dist = Join-Path $root 'dist\c2Lab'
    if (Test-Path -LiteralPath $dist) {
        Remove-Item -LiteralPath $dist -Recurse -Force
    }
    & dotnet publish $appProject -c Release -r win-x64 --self-contained true -o $dist
    Assert-LastExit 'dotnet publish'

    $exe = Join-Path $dist 'c2Lab.exe'
    if (-not (Test-Path -LiteralPath $exe)) {
        throw "发布产物缺少 c2Lab.exe"
    }
    $size = (Get-ChildItem -LiteralPath $dist -Recurse -File | Measure-Object -Property Length -Sum).Sum
    Write-Host "`n发布完成: $dist（$([math]::Round($size / 1MB, 1)) MB，$(Get-ChildItem -LiteralPath $dist -Recurse -File | Measure-Object | Select-Object -ExpandProperty Count) 个文件）" -ForegroundColor Green
    Write-Host "可直接运行: $exe" -ForegroundColor Green
}
else {
    Write-Step "构建 WinUI 3 前端（$configuration）"
    & dotnet build $appProject -c $configuration
    Assert-LastExit 'dotnet build'

    $exe = Join-Path $root "src\c2Lab.App\bin\$configuration\net8.0-windows10.0.19041.0\win-x64\c2Lab.exe"
    Write-Host "`n构建完成: $exe" -ForegroundColor Green
}
