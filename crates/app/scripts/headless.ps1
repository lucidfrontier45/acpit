# SPDX-License-Identifier: LicenseRef-MITNC-1.1
# Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

# Run from the workspace root after cargo build -p acpit-app.
param([string]$Exe = "target/debug/acpit-app.exe")
$ErrorActionPreference = "Stop"
$Exe = (Resolve-Path $Exe).Path
$out = (New-Item -Force -ItemType Directory target/acpit/headless).FullName
$work = (New-Item -ItemType Directory (Join-Path $out ([guid]::NewGuid().ToString()))).FullName
function Tap($t, $key) { @{t=$t; type="tap"; key=$key} }
function Check($name, $steps, $at, $key, $role, $theme="light", $scale=1) {
    $base = Join-Path $out $name
    # GPU initialization can consume the first seconds of the realtime clock.
    $steps = foreach ($step in $steps) {
        $copy = $step.Clone()
        if ($step.t -gt 0.4) { $copy.t += 2 }
        $copy
    }
    $at += 2
    $json = ConvertTo-Json -InputObject @($steps) -Depth 6
    [IO.File]::WriteAllText("$base.json", $json)
    & $Exe --size 1000x700 --scale $scale --theme $theme --realtime --script "$base.json" --at $at --tree "$base.tree" --snap "$base.png"
    if ($LASTEXITCODE -ne 0) { throw "Rune failed: $name" }
    $tree = Get-Content -Encoding UTF8 -Raw "$base.tree" | ConvertFrom-Json
    $node = $tree.elements | Where-Object { $_.key -eq $key -and $_.role -eq $role } | Select-Object -First 1
    if (!$node -or $node.rect[2] -le 0 -or $node.rect[3] -le 0) { throw "$name missing visible $role $key" }
    if ($tree.scale -ne $scale) { throw "Incorrect scale for $name" }
    if ($key -eq "preview" -and "A Markdown file." -notin $tree.elements.text) { throw "Preview did not render" }
    if ($name -eq "git" -and "Changed" -notin $tree.elements.text) { throw "Diff did not render" }
    if ($name -eq "editor" -and $node.text -notmatch "Edited") { throw "Typing failed" }
    if ($name -eq "resize" -and $node.rect[3] -lt 290) { throw "Resize failed" }
    if ($name -eq "dark" -and !$tree.dark_system) { throw "Expected dark mode" }
    Write-Host "OK $name"
}
function GitFixture {
    & git -C $work @args
    if ($LASTEXITCODE -ne 0) { throw "Fixture setup failed" }
}
try {
    GitFixture init -q
    $file = Join-Path $work demo.md
    [IO.File]::WriteAllLines($file, @("# Welcome","","A **Markdown** file.","","| Name | Value |","|---|---|","| Rows | 42 |",""))
    GitFixture add demo.md
    GitFixture -c user.name=Fixture -c user.email=fixture@example.org -c commit.gpgsign=false commit -qm base
    [IO.File]::AppendAllText($file, "Changed")
    $open = @((Tap 0.1 "welcome-open-folder"), @{t=0.4;type="file-dialog";paths=@($work.Replace("\","/"))})
    $md = $open + (Tap 1.4 "demo.md")
    $edit = $md + (Tap 1.9 "edit:demo.md") + @{t=2.1;type="type";text="Edited";every=0.04}
    $term = $open + (Tap 1.4 "terminal-toggle")
    Check initial @() 0.2 "welcome-open-folder" button
    Check explorer $open 1.4 "demo.md" button
    Check markdown $md 2.4 preview group
    Check editor ($edit + (Tap 2.65 "preview-toggle")) 3 "edit:demo.md" textbox
    Check git ($open + (Tap 1.5 git) + (Tap 2.0 "diff:Changes:demo.md")) 2.9 git-diff group
    Check terminal $term 2.5 terminal button
    Check acp ($open + (Tap 1.4 "acp-toggle")) 2.5 acp-start button
    Check settings @((Tap 0.2 settings)) 0.7 done button
    Check unsaved ($edit + (Tap 2.65 "close:1")) 3.1 prompt-confirm button
    Check dark $md 2.4 preview group dark 2
    Check resize ($term + @{t=2;type="drag";key="panel-resize";dx=0;dy=-80;dur=0.3}) 2.9 terminal button
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force
}
