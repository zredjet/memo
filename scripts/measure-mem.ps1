# リリースビルドを起動し、数秒後のメモリを表示して終了させる（Windows）。
#
#   scripts\measure-mem.ps1                空の無題タブ 1 枚
#   scripts\measure-mem.ps1 a.txt b.txt    ファイルを開いた状態
#
# Private がタスク マネージャーの「メモリ」列に近い値。
#
# 環境変数: MEMO_BIN、MEMO_WAIT、MEMO_SESSION_DIR（セッションの保存先。既定は使い捨てのディレクトリで、終わったら消す。
# 普段のセッションを読み書きしないため）。
#
# このファイルは BOM 付きの UTF-8 で保存する。BOM が無いと Windows PowerShell 5.1 が Shift_JIS として読み、
# 日本語の直後の " が文字の一部に取り込まれて、構文エラーになる（docs/M0-RESULTS.md「12」）。
param([Parameter(ValueFromRemainingArguments = $true)][string[]]$Files)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$bin = if ($env:MEMO_BIN) { $env:MEMO_BIN } else { Join-Path $root "target\release\shitagaki.exe" }
$wait = if ($env:MEMO_WAIT) { [int]$env:MEMO_WAIT } else { 5 }

$sessionDir = $null
if (-not $env:MEMO_SESSION_DIR) {
    $sessionDir = Join-Path ([System.IO.Path]::GetTempPath()) ("memo-measure-" + [guid]::NewGuid())
    New-Item -ItemType Directory -Path $sessionDir | Out-Null
    $env:MEMO_SESSION_DIR = $sessionDir
}

if (-not (Test-Path $bin)) {
    Write-Error "実行ファイルがありません: $bin（先に cargo build --release）"
}

$proc = if ($Files) { Start-Process -FilePath $bin -ArgumentList $Files -PassThru } else { Start-Process -FilePath $bin -PassThru }
try {
    Start-Sleep -Seconds $wait
    $proc.Refresh()
    if ($proc.HasExited) { Write-Error "起動に失敗したか、計測前に終了しました" }
    $private = [math]::Round($proc.PrivateMemorySize64 / 1MB, 1)
    $working = [math]::Round($proc.WorkingSet64 / 1MB, 1)
    Write-Output "files=$($Files.Count)  private_mb=$private  working_set_mb=$working"
}
finally {
    if (-not $proc.HasExited) { $proc.Kill(); $proc.WaitForExit() }
    if ($sessionDir) {
        Remove-Item -Recurse -Force $sessionDir -ErrorAction SilentlyContinue
        Remove-Item Env:\MEMO_SESSION_DIR
    }
}
