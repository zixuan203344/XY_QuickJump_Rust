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

    # 从白名单文件构建新目录。旧目录可能含用户自己的配置、历史或插件，不能就地清空。
    $dest = Join-Path $PSScriptRoot 'dist'
    $stage = Join-Path $PSScriptRoot ('.dist-' + [Guid]::NewGuid().ToString('N'))
    $plugin = Join-Path $stage 'plugin'
    $previous = $null
    try {
        New-Item -ItemType Directory -Path $plugin -Force | Out-Null
        foreach ($exe in 'xy-quickjump.exe', 'xy-quickjump-core.exe') {
            Copy-Item -LiteralPath "target\release\$exe" -Destination $stage
        }
        foreach ($file in 'Everything64.dll', 'get_tabs.lua') {
            Copy-Item -LiteralPath "assets\$file" -Destination $plugin
        }
        if (Test-Path -LiteralPath $dest) {
            $active = Get-Process -Name 'xy-quickjump','xy-quickjump-core' -ErrorAction SilentlyContinue |
                Where-Object { $_.Path -and ([IO.Path]::GetDirectoryName($_.Path) -eq $dest) }
            if ($active) { throw '发布目录正在运行，请先退出该目录的图形程序和核心。' }
            $backup = Join-Path $PSScriptRoot 'backups'
            New-Item -ItemType Directory -Force -Path $backup | Out-Null
            $previous = Join-Path $backup ('dist-' + (Get-Date -Format 'yyyyMMdd-HHmmss-fffffff'))
            [IO.Directory]::Move($dest, $previous)
            Write-Host "旧版本及用户数据已保留：$previous"
        }
        try {
            [IO.Directory]::Move($stage, $dest)
        } catch {
            if ($previous -and !(Test-Path -LiteralPath $dest)) {
                [IO.Directory]::Move($previous, $dest)
            }
            throw
        }
        Write-Host "发布完成：$dest"
    } finally {
        if (Test-Path -LiteralPath $stage) {
            Remove-Item -LiteralPath $stage -Recurse -Force
        }
    }
} finally {
    Pop-Location
}
