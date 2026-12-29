# Compila o app e gera os instaladores:
#   dist\AsterLink-instalar.exe             para publicar (sem servidor)
#   server\publico\AsterLink-instalar.exe   para os amigos, se existir server\convite.txt
#   dist\AsterLink-servidor.zip             o servidor pronto para publicar (se houver worker-build)
#
#   powershell -ExecutionPolicy Bypass -File installer\gerar.ps1
$ErrorActionPreference = "Stop"
$raiz = Split-Path $PSScriptRoot
Set-Location $raiz

$nsis = (Get-Command makensis -ErrorAction SilentlyContinue).Source
if (-not $nsis) { $nsis = "$env:LOCALAPPDATA\tauri\NSIS\makensis.exe" }
if (-not (Test-Path $nsis)) { throw "Falta o NSIS (makensis): https://nsis.sourceforge.io" }

# Os programas compilados guardam caminhos; sem isto levariam o seu nome de usuario.
# Vale a ultima troca que combinar, por isso a pasta do projeto vem depois.
$env:CARGO_ENCODED_RUSTFLAGS = @(
    "--remap-path-prefix=$env:USERPROFILE=~",
    "--remap-path-prefix=$raiz=asterlink",
    "-Ctarget-feature=+crt-static"
) -join [char]0x1f
# A tela vai dentro do .exe, e o cargo nem sempre nota que so ela mudou.
(Get-Item src-tauri\src\main.rs).LastWriteTime = Get-Date
cargo build --release -p asterlink --features custom-protocol
if ($LASTEXITCODE) { throw "a compilacao falhou" }
$alvo = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
New-Item -ItemType Directory -Force dist | Out-Null
$exe = "$alvo\release\asterlink.exe"
# A copia solta e so uma conveniencia: com o app aberto, o arquivo esta preso.
try { Copy-Item $exe dist\AsterLink.exe -Force }
catch { Write-Warning "dist\AsterLink.exe esta em uso (app aberto); ficou o antigo." }

$versao = (Get-Content src-tauri\tauri.conf.json -Raw | ConvertFrom-Json).version
$comum = @("/V2", "/INPUTCHARSET", "UTF8", "/DVERSAO=$versao", "/DEXE=$exe")
$motores = "$alvo\motor"
New-Item -ItemType Directory -Force $motores | Out-Null

# O NSIS faz a instalacao; a janela do ASTERLINK o leva dentro e o roda calado.
function New-Instalador($motor, $saida, $extra) {
    & $nsis @comum @extra "/DSAIDA=$motor" "$raiz\installer\asterlink.nsi"
    if ($LASTEXITCODE) { throw "o instalador falhou" }
    $env:ASTERLINK_MOTOR = $motor
    # Como no app: a tela vai dentro do .exe.
    (Get-Item installer\janela\src\main.rs).LastWriteTime = Get-Date
    cargo build --release -p asterlink-instalador --features custom-protocol
    $falhou = $LASTEXITCODE
    $env:ASTERLINK_MOTOR = $null
    if ($falhou) { throw "a janela do instalador nao compilou" }
    Copy-Item "$alvo\release\asterlink-instalador.exe" $saida -Force
}

New-Instalador "$motores\publico.exe" "$raiz\dist\AsterLink-instalar.exe" @()

if (Test-Path server\convite.txt) {
    New-Instalador "$motores\amigos.exe" "$raiz\server\publico\AsterLink-instalar.exe" @("/DSERVIDOR=$raiz\server\convite.txt")
    Write-Output "Instalador dos amigos: server\publico\AsterLink-instalar.exe"
}
# O motor dos amigos leva o endereco do servidor: nao fica sobrando.
Remove-Item -Recurse -Force $motores
Write-Output "Instalador publico: dist\AsterLink-instalar.exe"

# Assina o instalador publico: o app so instala atualizacao com esta assinatura.
$chave = "$env:USERPROFILE\.asterlink-assinatura\chave.b64"
Remove-Item dist\versao.json -ErrorAction SilentlyContinue
if (Test-Path $chave) {
    cargo run -q --release -p modlink-core --example assinar -- $chave $versao dist\AsterLink-instalar.exe dist\versao.json
    if ($LASTEXITCODE) { throw "a assinatura falhou" }
    Write-Output "Assinatura: dist\versao.json"
} else {
    Write-Warning "Sem chave de assinatura: dist\versao.json nao foi gerado."
}

if (Get-Command worker-build -ErrorAction SilentlyContinue) {
    $env:CARGO_ENCODED_RUSTFLAGS = @(
        "--remap-path-prefix=$env:USERPROFILE=~",
        "--remap-path-prefix=$raiz=asterlink"
    ) -join [char]0x1f
    Push-Location server
    worker-build --release
    $falhou = $LASTEXITCODE
    Pop-Location
    if ($falhou) { throw "o servidor nao compilou" }

    $pacote = "$raiz\dist\pacote\AsterLink-servidor"
    if (Test-Path $pacote) { Remove-Item -Recurse -Force $pacote }
    New-Item -ItemType Directory -Force "$pacote\build\worker", "$pacote\publico" | Out-Null
    Copy-Item server\build\index.js, server\build\index_bg.wasm "$pacote\build"
    Copy-Item server\build\worker\* "$pacote\build\worker"
    Copy-Item server\publico\LEIA-ME.txt "$pacote\publico"
    # Quem baixa nao compila: sai o bloco [build].
    $utf8 = New-Object System.Text.UTF8Encoding $false
    $toml = [IO.File]::ReadAllText("$raiz\server\wrangler.toml", $utf8) -replace "`r", ""
    $toml = $toml -replace '(?s)\[build\]\n.*?\n\n', '' -replace '\Aname = "asterlink"', 'name = "asterlink-server"'
    [IO.File]::WriteAllText("$pacote\wrangler.toml", $toml, $utf8)
    Compress-Archive -Path "$pacote\*" -DestinationPath dist\AsterLink-servidor.zip -Force
    Write-Output "Servidor: dist\AsterLink-servidor.zip"
}
$env:CARGO_ENCODED_RUSTFLAGS = $null
