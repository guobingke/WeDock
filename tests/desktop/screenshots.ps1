# Capture only the isolated test desktop's process windows.
# No reads of live accounts, desktop pixels or the clipboard.
$ErrorActionPreference = "Stop"
$previous = $env:WEDOCK_TEST_FRAMES
$capture = $null
Push-Location (Join-Path $PSScriptRoot "../..")
try {
    $run = Join-Path "work" ("gallery-" + [Guid]::NewGuid().ToString("N"))
    $capture = (New-Item -ItemType Directory -Path $run).FullName
    $env:WEDOCK_TEST_FRAMES = $capture
    cargo test --release --offline --locked --features desktop-tests --target-dir target/qa --test desktop gallery::screenshots -- --ignored --exact --test-threads=1
    if ($LASTEXITCODE -ne 0) { throw "Screenshot fixture failed." }
    Add-Type -AssemblyName System.Drawing
    $output = (New-Item -ItemType Directory -Path "assets/screenshots" -Force).FullName
    foreach ($name in "overview", "compact", "dark", "settings") {
        $bitmap = [Drawing.Bitmap]::FromFile((Join-Path $capture "$name.bmp"))
        try {
            $dest = Join-Path $output "$name.png"
            $bitmap.Save($dest, [Drawing.Imaging.ImageFormat]::Png)
            Write-Host "$name $($bitmap.Width)x$($bitmap.Height) -> $dest"
        } finally {
            $bitmap.Dispose()
        }
    }
} finally {
    if ($capture -and (Test-Path -LiteralPath $capture)) {
        $target = (Resolve-Path -LiteralPath $capture).ProviderPath
        $work = (Resolve-Path -LiteralPath "work").ProviderPath
        if ([IO.Path]::GetDirectoryName($target) -eq $work -and
            [IO.Path]::GetFileName($target) -match '^gallery-[a-f0-9]{32}$') {
            Remove-Item -LiteralPath $target -Recurse -Force -ErrorAction Continue
        }
    }
    Pop-Location
    $env:WEDOCK_TEST_FRAMES = $previous
}
