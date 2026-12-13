param(
    [Parameter(Mandatory)]
    [ValidateSet('x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc')]
    [string] $Target
)

$architecture = ($Target -split '-', 2)[0]
$ErrorActionPreference = 'Stop'
$manifest = 'demos/gameplay-aot/Cargo.toml'
$build = Join-Path $env:RUNNER_TEMP 'rustia-player-target'
$features = 'player-jit,aot-evidence'
cargo build --locked --release --manifest-path $manifest --target-dir $build --target $target --features $features --bin rustia-player-live
if ($LASTEXITCODE -ne 0) { throw 'Player build failed' }
cargo test --locked --release --manifest-path $manifest --target-dir $build --target $target --features $features --test live_edit_effects
if ($LASTEXITCODE -ne 0) { throw 'Player effect tests failed' }
$install = Join-Path $env:RUNNER_TEMP ("rustia-player-" + [Guid]::NewGuid().ToString('N'))
$firewallRule = Split-Path -Leaf $install
New-Item -ItemType Directory -Path $install | Out-Null
try {
  $game = Join-Path $install 'game.exe'
  Copy-Item -LiteralPath (Join-Path $build "$target/release/rustia-player-live.exe") -Destination $game
  "game sha256=$((Get-FileHash -LiteralPath $game -Algorithm SHA256).Hash.ToLowerInvariant())"
  # Windows program firewall rules can allow loopback connections.
  # Use the hosted runner's existing GitHub connection as the control.
  $address = Resolve-DnsName github.com -Type A | Where-Object Type -eq A | Select-Object -First 1 -ExpandProperty IPAddress
  if (-not $address) { throw 'GitHub network control has no IPv4 address' }
  $probe = "${address}:443"
  $mods = Join-Path $install 'mods'
  Push-Location -LiteralPath $install
  try {
    $control = & $game $mods $probe --probe-reachable
    if ($LASTEXITCODE -ne 0 -or ($control -join "`n") -ne 'network probe reachable') {
      throw "Installed player could not reach the network control before isolation: $control"
    }
    $control
    try {
      New-NetFirewallRule -Name $firewallRule -DisplayName $firewallRule -Direction Outbound -Action Block -Program $game -Profile Any | Out-Null
      $output = & $game $mods $probe
      $expected = @(
        'network probe blocked'
        "windows ${architecture}: interpreted=20 sleeping=10 compiled=20 edited_score=80 stock_score=50 listeners=1,1 stale=rejected retired_bytes=0"
      )
      if ($LASTEXITCODE -ne 0 -or ($output -join "`n") -ne ($expected -join "`n")) {
        throw "Installed player produced an unexpected receipt: $output"
      }
      $output
    } finally {
      if (Get-NetFirewallRule -Name $firewallRule -ErrorAction SilentlyContinue) {
        Remove-NetFirewallRule -Name $firewallRule
      }
    }
    $control = & $game $mods $probe --probe-reachable
    if ($LASTEXITCODE -ne 0 -or ($control -join "`n") -ne 'network probe reachable') {
      throw "Installed player could not reach the network control after isolation: $control"
    }
    $control
  } finally {
    Pop-Location
  }
} finally {
  Remove-Item -LiteralPath $install -Recurse -Force
}
