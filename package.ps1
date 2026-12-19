param([switch]$Offline)

$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    $cargo = if (Get-Command cargo.exe -ErrorAction SilentlyContinue) {
        'cargo.exe'
    } else {
        Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
    }
    $options = @('build', '--release', '--locked', '--bins', '--target-dir', 'target')
    if ($Offline) { $options += '--offline' }
    & $cargo @options
    if ($LASTEXITCODE -ne 0) { throw "Cargo 构建失败：$LASTEXITCODE" }

    # 仅更新发布文件，不删除用户已有的配置、历史或其他文件。
    $dest = Join-Path $PSScriptRoot 'dist'
    $plugin = Join-Path $dest 'plugin'
    New-Item -ItemType Directory -Force -Path $plugin | Out-Null
    foreach ($exe in 'xy-quickjump.exe', 'xy-quickjump-core.exe') {
        Copy-Item -LiteralPath "target\release\$exe" -Destination $dest -Force
    }
    foreach ($file in 'Everything64.dll', 'get_tabs.lua') {
        Copy-Item -LiteralPath "assets\$file" -Destination $plugin -Force
    }
    Write-Host "发布完成：$dest"
} finally {
    Pop-Location
}
