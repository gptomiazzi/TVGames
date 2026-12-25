# Configuração inicial do TVGames no Windows (lado do PC).
#
# Rode na pasta do repositório, num PowerShell normal (não precisa ser administrador):
#   powershell -ExecutionPolicy Bypass -File .\setup.ps1
#
# Pode rodar de novo quando quiser: o que já está pronto é pulado.
# -Verificar apenas confere o que falta, sem instalar nem mudar nada.

param([switch]$Verificar)

$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $PSScriptRoot

function Titulo($texto) { Write-Host "`n== $texto ==" -ForegroundColor Cyan }
function Ok($texto) { Write-Host "  [ok] $texto" -ForegroundColor Green }
function Falta($texto) { Write-Host "  [falta] $texto" -ForegroundColor Yellow }
function Info($texto) { Write-Host "  $texto" }

function Perguntar($pergunta, [bool]$padraoSim = $true) {
    $opcoes = if ($padraoSim) { '[S/n]' } else { '[s/N]' }
    $r = Read-Host "  $pergunta $opcoes"
    if ([string]::IsNullOrWhiteSpace($r)) { return $padraoSim }
    return $r.Trim().ToLower().StartsWith('s')
}

function Instalar-Winget($id, $nome, $extra = @()) {
    if (-not (Get-Command winget -ErrorAction SilentlyContinue)) {
        throw "winget não encontrado. Instale $nome manualmente e rode o setup de novo."
    }
    Info "instalando $nome pelo winget..."
    & winget install --id $id -e --accept-package-agreements --accept-source-agreements @extra
    if ($LASTEXITCODE -ne 0) { throw "a instalação de $nome falhou (winget saiu com $LASTEXITCODE)" }
}

function Recarregar-Path {
    $env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' +
                [Environment]::GetEnvironmentVariable('Path', 'User')
    $cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
    if ((Test-Path $cargoBin) -and ($env:Path -notlike "*$cargoBin*")) { $env:Path += ";$cargoBin" }
}

function Tem-Sunshine {
    (Get-Service -Name SunshineService -ErrorAction SilentlyContinue) -or
        (Test-Path (Join-Path $env:ProgramFiles 'Sunshine\sunshine.exe'))
}

function Tem-Apollo {
    (Get-Service -Name ApolloService -ErrorAction SilentlyContinue) -or
        (Test-Path (Join-Path $env:ProgramFiles 'Apollo\sunshine.exe'))
}

# Endereço do painel web: a porta dele é a "port" do sunshine.conf + 1.
function Url-Painel($servidor) {
    $porta = 47989
    $conf = Join-Path $env:ProgramFiles "$servidor\config\sunshine.conf"
    if (Test-Path $conf) {
        $m = Select-String -LiteralPath $conf -Pattern '^\s*port\s*=\s*(\d+)' | Select-Object -First 1
        if ($m) { $porta = [int]$m.Matches[0].Groups[1].Value }
    }
    return "https://localhost:$($porta + 1)"
}

function Tem-MSVC {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    if (-not (Test-Path $vswhere)) { return $false }
    $vs = & $vswhere -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    return [bool]$vs
}

if (-not (Test-Path '.\Cargo.toml')) { throw 'rode o setup.ps1 de dentro da pasta do repositório TVGames' }
Recarregar-Path
$pendencias = @()

# 1. Programas necessários ---------------------------------------------------
Titulo 'Programas necessários'

if (Tem-Apollo) { Ok 'Apollo' }
if (Tem-Sunshine) { Ok 'Sunshine' }
elseif (Tem-Apollo) { Info 'Sunshine não instalado: o Apollo será usado no lugar dele' }
elseif ($Verificar) { Falta 'Sunshine'; $pendencias += 'Sunshine' }
elseif (Perguntar 'Sunshine não encontrado. Instalar agora?') { Instalar-Winget 'LizardByte.Sunshine' 'Sunshine' }
else { throw 'o TVGames precisa do Sunshine' }

if (Tem-MSVC) { Ok 'Ferramentas de compilação C++ (MSVC)' }
elseif ($Verificar) { Falta 'Ferramentas de compilação C++ (MSVC)'; $pendencias += 'MSVC' }
elseif (Perguntar 'Ferramentas de compilação C++ (necessárias para o Rust) não encontradas. Instalar agora? (alguns GB)') {
    Instalar-Winget 'Microsoft.VisualStudio.2022.BuildTools' 'Build Tools do Visual Studio' @(
        '--override', '--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended')
}
else { throw 'sem as ferramentas de compilação não dá para compilar o tvgames' }

if (Get-Command cargo -ErrorAction SilentlyContinue) { Ok "Rust ($(& cargo --version))" }
elseif ($Verificar) { Falta 'Rust (rustup)'; $pendencias += 'Rust' }
elseif (Perguntar 'Rust não encontrado. Instalar agora?') {
    Instalar-Winget 'Rustlang.Rustup' 'Rust'
    Recarregar-Path
    & rustup default stable
}
else { throw 'sem o Rust não dá para compilar o tvgames' }

if ($Verificar) {
    Titulo 'Resumo'
    if ($pendencias) { Info "faltam: $($pendencias -join ', '). Rode sem -Verificar para instalar." }
    else { Ok 'tudo pronto para instalar o tvgames' }
    $cfg = Join-Path $env:APPDATA 'tvgames\config.toml'
    if (Test-Path $cfg) { Ok "config já existe em $cfg" } else { Falta "config ($cfg) ainda não foi criada" }
    return
}

# 2. Compilar e instalar o tvgames --------------------------------------------
Titulo 'Instalando o tvgames'
& cargo install --path . --locked
if ($LASTEXITCODE -ne 0) { throw 'cargo install falhou' }
Recarregar-Path
$tvgames = Join-Path $env:USERPROFILE '.cargo\bin\tvgames.exe'
Ok "instalado em $tvgames"

# 3. Config -------------------------------------------------------------------
Titulo 'Configuração'
$cfgPath = Join-Path $env:APPDATA 'tvgames\config.toml'
if (Test-Path $cfgPath) {
    Ok "config já existe em $cfgPath (não foi alterada)"
} else {
    $servidor = 'Sunshine'
    if (Tem-Apollo) {
        if (-not (Tem-Sunshine) -or (Perguntar 'Publicar os jogos no Apollo, em vez do Sunshine?')) { $servidor = 'Apollo' }
    }
    $url = Url-Painel $servidor
    Info "O tvgames publica os jogos pelo painel web do $servidor."
    Info "Se ainda não fez isso, abra $url no navegador e crie o usuário e a"
    Info "senha do $servidor (o aviso de certificado é normal, é o próprio PC)."
    Start-Process $url -ErrorAction SilentlyContinue
    Read-Host '  Quando tiver o usuário e a senha, aperte Enter'
    $usuario = Read-Host "  Usuário do $servidor"
    $seguro = Read-Host "  Senha do $servidor" -AsSecureString
    $senha = [Runtime.InteropServices.Marshal]::PtrToStringAuto(
        [Runtime.InteropServices.Marshal]::SecureStringToBSTR($seguro))
    # A senha vai por variável de ambiente, não pela linha de comando.
    $env:TVGAMES_SUNSHINE_PASSWORD = $senha
    try { & $tvgames init --server $servidor.ToLower() --url $url --sunshine-user $usuario }
    finally { Remove-Item Env:TVGAMES_SUNSHINE_PASSWORD -ErrorAction SilentlyContinue; $senha = $null }
    if ($LASTEXITCODE -ne 0) { throw 'tvgames init falhou' }
    Ok "config criada em $cfgPath"
}

# 4. API para o app da TV -----------------------------------------------------
Titulo 'Serviço para o app da TV'
cmd /c "schtasks /query /tn tvgames-serve >nul 2>&1"
if ($LASTEXITCODE -eq 0) {
    Ok 'tarefa tvgames-serve já existe'
} elseif (Perguntar 'Iniciar a API do TVGames (porta 47900) sempre que entrar no Windows?') {
    $acao = "conhost.exe --headless `"$tvgames`" serve --bind 0.0.0.0:47900"
    schtasks /create /tn tvgames-serve /sc onlogon /rl limited /tr $acao /f | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'não consegui criar a tarefa tvgames-serve' }
    schtasks /run /tn tvgames-serve | Out-Null
    Ok 'tarefa tvgames-serve criada e iniciada'
}

if (Get-NetFirewallRule -DisplayName 'tvgames serve' -ErrorAction SilentlyContinue) {
    Ok 'firewall já libera a porta 47900'
} elseif (Perguntar 'Liberar a porta 47900 no firewall (só rede privada)? Vai pedir permissão de administrador.') {
    $regra = "New-NetFirewallRule -DisplayName 'tvgames serve' -Direction Inbound -Protocol TCP -LocalPort 47900 -Action Allow -Profile Private"
    Start-Process powershell -Verb RunAs -Wait -ArgumentList '-NoProfile', '-Command', $regra
    if (Get-NetFirewallRule -DisplayName 'tvgames serve' -ErrorAction SilentlyContinue) { Ok 'porta 47900 liberada' }
    else { Falta 'a regra do firewall não foi criada' }
}

# 5. Área de Trabalho Remota --------------------------------------------------
Titulo 'Área de Trabalho Remota'
# Sem administrador o Windows nega a consulta a uma tarefa do SYSTEM. O instalador só
# copia o script depois de criar a tarefa, então o arquivo indica que ela existe.
$liberarTela = Join-Path $env:ProgramFiles 'TVGames\liberar-tela.ps1'
if (Test-Path -LiteralPath $liberarTela) {
    Ok 'tarefa tvgames-liberar-tela já existe'
} else {
    Info 'Com a Área de Trabalho Remota aberta, o servidor não consegue abrir jogos. O TVGames pode'
    Info 'encerrar essa conexão sozinho quando você tentar abrir um. O PC fica desbloqueado na tela.'
    if (Perguntar 'Ativar isso? Vai pedir permissão de administrador.' $false) {
        $instalar = Join-Path $PSScriptRoot 'windows\instalar-liberar-tela.ps1'
        Start-Process powershell -Verb RunAs -Wait -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$instalar`""
        if (Test-Path -LiteralPath $liberarTela) { Ok 'tarefa tvgames-liberar-tela criada' }
        else { Falta 'a tarefa tvgames-liberar-tela não foi criada' }
    }
}

# 6. Conferir e publicar ------------------------------------------------------
Titulo 'Conferindo'
& $tvgames doctor
Titulo 'Jogos encontrados'
& $tvgames scan
if (Perguntar 'Publicar esses jogos agora (tvgames sync)?') {
    & $tvgames sync
}

Titulo 'Pronto'
Info "Para adicionar jogos avulsos, emuladores ou esconder jogos, edite $cfgPath"
Info '(exemplos no README) e rode "tvgames sync" de novo.'
Info 'O app da TV (pasta tv-app) se instala à parte; veja a seção tv-app do README.'
