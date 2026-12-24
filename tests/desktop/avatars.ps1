# A private desktop has no physical display. Build a throwaway copy whose
# screen read alone is replaced by the marked mock window's own paint output.
# Keep both source and target separate: never replace a shippable executable.
$ErrorActionPreference = "Stop"
$root = $null
Push-Location (Join-Path $PSScriptRoot "../..")
try {
    $dir = Join-Path "work" ("tests-avatar-" + [Guid]::NewGuid().ToString("N"))
    $root = (New-Item -ItemType Directory -Path $dir).FullName
    Copy-Item -Path "Cargo.toml", "Cargo.lock", "src", "tests", "build.rs", ".cargo" -Destination $root -Recurse
    $client = Join-Path $root "src/client.rs"
    $code = [IO.File]::ReadAllText($client)
    $screenRead = 'BitBlt(dc, 0, 0, sw, sh, screen, br.left, br.top, SRCCOPY) != 0'
    if ($code.IndexOf($screenRead) -lt 0 -or $code.IndexOf($screenRead) -ne $code.LastIndexOf($screenRead)) {
        throw "Avatar screen read changed: update the private display fixture."
    }
    $testRead = @'
{
                    let mock = GetPropW(hwnd, w!("WEDOCK_AVATAR")) as usize;
                    let marked = matches!(mock, 0x1818ed | 0xed1818);
                    let saved = SaveDC(dc);
                    let painted = marked && saved > 0
                        && SetViewportOrgEx(dc, -tl.x, -tl.y, null_mut()) != 0
                        && windows_sys::Win32::Storage::Xps::PrintWindow(hwnd, dc, 1) != 0;
                    if saved > 0 { RestoreDC(dc, saved); }
                    painted
                }
'@
    [IO.File]::WriteAllText($client, $code.Replace($screenRead, $testRead), [Text.UTF8Encoding]::new($false))
    cargo test --release --offline --locked --features desktop-tests --manifest-path (Join-Path $root "Cargo.toml") --target-dir (Join-Path $root "target") --test desktop identity::sidebar_uses_each_visible_accounts_own_avatar -- --exact --ignored --nocapture
    if ($LASTEXITCODE -ne 0) { throw "Avatar integration failed." }
} finally {
    if ($root -and (Test-Path -LiteralPath $root)) {
        $target = (Resolve-Path -LiteralPath $root).ProviderPath
        $work = (Resolve-Path -LiteralPath "work").ProviderPath
        if ([IO.Path]::GetDirectoryName($target) -eq $work -and
            [IO.Path]::GetFileName($target) -match '^tests-avatar-[a-f0-9]{32}$') {
            Remove-Item -LiteralPath $target -Recurse -Force -ErrorAction Continue
        }
    }
    Pop-Location
}
