# Capture only the isolated test desktop's process windows.
# No reads of live accounts, desktop pixels or the clipboard.
$ErrorActionPreference = "Stop"
$previous = $env:WEDOCK_TEST_FRAMES
Push-Location (Join-Path $PSScriptRoot "../..")
try {
    $run = Join-Path "work" ("gallery-" + [Guid]::NewGuid().ToString("N"))
    $capture = (New-Item -ItemType Directory -Path $run).FullName
    $env:WEDOCK_TEST_FRAMES = $capture
    cargo test --release --offline --locked --test desktop gallery::screenshots -- --ignored --exact --test-threads=1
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
    Pop-Location
    $env:WEDOCK_TEST_FRAMES = $previous
}
