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
        $files = 'xy-quickjump.exe','xy-quickjump-core.exe','plugin/Everything64.dll','plugin/get_tabs.lua'
        foreach ($file in $files) {
            Copy-Item -LiteralPath (Join-Path 'target\release' $file) -Destination (Join-Path $stage $file)
        }
        # 更新器只接受版本匹配的 ZIP、同名 SHA-256 和四个规范相对路径。
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $version = (Get-Item -LiteralPath "$stage\xy-quickjump.exe").VersionInfo.ProductVersion
        $release = Join-Path $PSScriptRoot "release\v$version"
        New-Item -ItemType Directory -Force -Path $release | Out-Null
        $name = "XY_QuickJump_Rust-v$version-windows-x64.zip"
        $archive = Join-Path $release $name
        $temp = "$stage.zip"
        try {
            $zip = [IO.Compression.ZipFile]::Open($temp, 'Create')
            try {
                foreach ($file in $files) {
                    [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, (Join-Path $stage $file), $file)
                }
            } finally { $zip.Dispose() }
            $hash = (Get-FileHash -LiteralPath $temp -Algorithm SHA256).Hash.ToLowerInvariant()
            Move-Item -LiteralPath $temp -Destination $archive -Force
            [IO.File]::WriteAllText("$archive.sha256", "$hash  $name`n", [Text.Encoding]::ASCII)
            Write-Host "GitHub 发布包：$archive 及 .sha256"
        } finally {
            if (Test-Path -LiteralPath $temp) { Remove-Item -LiteralPath $temp -Force }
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
