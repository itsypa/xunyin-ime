<#
.SYNOPSIS
    更新随包分发的 librime 预编译产物（x64 + x86）。

.DESCRIPTION
    从 rime/librime 的 Release 里取指定版本的 Windows-msvc 预编译包，替换：
      xunyin-ime\rime\{rime.dll, rime.lib, rime_api*.h, rime_levers_api.h, rime_dict_manager.exe}
      xunyin-ime\rime-x86\{同上}

    不动 rime\data（词库/方案是我们自己的），也不动用户数据目录。
    升级后第一次启动时，引擎会发现 installation.yaml 里的 rime_version 与
    rime.dll 版本不一致，自动完整部署一次（重建索引），无需手工清理缓存。

.PARAMETER Version
    librime 版本号，例如 1.18.0。

.EXAMPLE
    .\tools\update-librime.ps1 -Version 1.18.0
#>
param(
    [Parameter(Mandatory = $true)]
    [string]$Version,
    [string]$RepoRoot = (Split-Path -Parent $PSScriptRoot)
)

$ErrorActionPreference = "Stop"

if ($Version -notmatch '^\d+\.\d+\.\d+$') {
    throw "版本号格式应为 x.y.z，收到：$Version"
}

$imeDir = Join-Path $RepoRoot "xunyin-ime"
$stage = Join-Path ([System.IO.Path]::GetTempPath()) ("xunyin-librime-" + [Guid]::NewGuid().ToString("N").Substring(0, 8))
New-Item -ItemType Directory -Force $stage | Out-Null

function Get-Remote([string]$url, [string]$out) {
    $headers = @{}
    if ($env:GITHUB_TOKEN) { $headers["Authorization"] = "Bearer $($env:GITHUB_TOKEN)" }
    Write-Host "  GET $url"
    Invoke-WebRequest -Uri $url -OutFile $out -Headers $headers -TimeoutSec 900
}

function Find-7z {
    $candidates = @(
        "$env:ProgramFiles\7-Zip\7z.exe",
        "${env:ProgramFiles(x86)}\7-Zip\7z.exe",
        "C:\Program Files\7-Zip\7z.exe"
    ) | Where-Object { $_ -and (Test-Path $_) }
    if ($candidates) { return $candidates[0] }
    $cmd = Get-Command 7z -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    throw "找不到 7z.exe（解压 librime 压缩包需要，装 7-Zip 或把 7z 放进 PATH）"
}

$sevenZip = Find-7z
try {
    foreach ($arch in @("x64", "x86")) {
        Write-Host "== librime $Version ($arch) =="
        $name = "rime-$Version-Windows-msvc-$arch.7z"
        $url = "https://github.com/rime/librime/releases/download/$Version/$name"
        $pkg = Join-Path $stage $name
        Get-Remote $url $pkg

        $dst = Join-Path $stage "lib-$arch"
        & $sevenZip x $pkg "-o$dst" -y | Out-Null

        $dist = Join-Path $dst "dist"
        $dll = Join-Path $dist "lib\rime.dll"
        $lib = Join-Path $dist "lib\rime.lib"
        # 只有 x64 随包分发 rime_dict_manager.exe（pack-installer.ps1 用它导词典）；
        # x86 那边不需要，别把 32 位 exe 塞进仓库。
        $dictMgr = if ($arch -eq "x64") { Join-Path $dist "bin\rime_dict_manager.exe" } else { $null }
        foreach ($f in @($dll, $lib) + @($dictMgr)) {
            if ($f -and -not (Test-Path $f)) { throw "$name 里缺少 $f" }
        }

        # 版本自检：包里的 version-info.txt 必须真的写着这个版本
        $info = Join-Path $dst "version-info.txt"
        if (-not (Test-Path $info)) { throw "$name 里缺少 version-info.txt" }
        $lines = Get-Content $info | ForEach-Object { $_.Trim() }
        if ($lines -notcontains $Version) {
            throw "$name 的 version-info.txt 与请求的版本 $Version 不一致：$($lines -join ' / ')"
        }

        $target = if ($arch -eq "x64") { Join-Path $imeDir "rime" } else { Join-Path $imeDir "rime-x86" }
        Copy-Item $dll (Join-Path $target "rime.dll") -Force
        Copy-Item $lib (Join-Path $target "rime.lib") -Force
        if ($dictMgr) { Copy-Item $dictMgr (Join-Path $target "rime_dict_manager.exe") -Force }
        Get-ChildItem (Join-Path $dist "include") -File -Filter "*.h" |
            Copy-Item -Destination $target -Force
        # 早期手工构建留下的导出表文件；上游预编译包不带，也不再需要
        foreach ($stale in @("rime.def", "rime.exp")) {
            $p = Join-Path $target $stale
            if (Test-Path $p) { Remove-Item $p -Force; Write-Host "  删除过期文件 $stale" }
        }

        $v = (Get-Item $dll).VersionInfo.FileVersionRaw
        Write-Host ("  {0}: rime.dll {1:N0} 字节（{2}）" -f $arch, (Get-Item $dll).Length, $v)
    }
} finally {
    Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host "librime $Version 更新完成（rime\data 未改动；首次启动会自动重建索引）"
