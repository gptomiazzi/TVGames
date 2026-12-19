# TVGames

Ponte PC → TV: os jogos do PC (Steam, Heroic, Hydra) e emuladores (PCSX2, DuckStation,
RetroArch para SNES/N64, …) aparecem num app na Android TV. Escolheu o card, o jogo abre
no PC e é transmitido para a TV com o controle Bluetooth da TV.

## Peças

- **Sunshine** (PC) + **Moonlight** (TV): streaming e controle. Não fazem parte deste repo.
- **`tvgames`** (Rust, raiz do repo): descobre os jogos, gera capas, publica os apps no
  Sunshine, prepara a tela durante a sessão e serve a biblioteca para a TV.
- **`tv-app/`** (Android TV, Kotlin + Compose for TV): a interface de cards. Ao escolher um
  jogo, abre o Moonlight direto nele (`ShortcutTrampoline` com o id do app no Sunshine).

## `tvgames`

```sh
cargo install --path .
tvgames init                 # cria ~/.config/tvgames/config.toml (permissão 600; Windows: %APPDATA%)
tvgames scan                 # lista jogos encontrados e os ignorados (com motivo)
tvgames sync                 # capas + publica/atualiza os apps no Sunshine
tvgames serve                # API para o app da TV (porta 47900); ver systemd abaixo
tvgames doctor               # checa Sunshine, tela, TV (ADB) e providers
tvgames cheevos login --user <nome> --api-key <web-api-key>   # RetroAchievements
```

Usados pelo Sunshine (configurados pelo `sync` em cada app):

- `tvgames launch <id>`: abre o jogo e espera ele fechar; ao sair do stream, encerra a
  árvore de processos inteira.
- `tvgames session start|stop`: tela de stream como principal, script KWin que leva
  janelas novas para ela e atalho **Select + Start (segurar 1 s)** para sair.

Fontes de jogos (`src/providers/`): Steam, Heroic (sideload/Epic), Hydra, emuladores por
configuração (`[emulators.<nome>]` no `config.toml`, sem recompilar) e jogos avulsos, direto
pelo executável:

```toml
[games.until-dawn]
title = "Until Dawn"
exe = 'S:\Until Dawn\Windows\Bates\Binaries\Win64\Bates-Win64-Shipping.exe'
art = "https://shared.steamstatic.com/store_item_assets/steam/apps/2172010/library_600x900_2x.jpg"
wait_dir = 'S:\Until Dawn\Windows'   # opcional; padrão: a pasta do exe
```

O jogo conta como aberto enquanto houver processo rodando de `wait_dir`. PS1/PS2 numa mesma
pasta são separados lendo o `SYSTEM.CNF` do disco. Capas: cache da Steam, Heroic,
libretro-thumbnails (com busca aproximada) e SteamGridDB opcional.

Serviço da API:

```ini
# ~/.config/systemd/user/tvgames-serve.service
[Service]
ExecStart=%h/.cargo/bin/tvgames serve --bind 0.0.0.0:47900
Restart=on-failure
[Install]
WantedBy=default.target
```

### Windows

**Setup rápido:** na pasta do repositório, rode

```powershell
powershell -ExecutionPolicy Bypass -File .\setup.ps1
```

Ele confere e oferece instalar o Sunshine, as ferramentas de compilação C++ e o Rust (pelo
`winget`), compila e instala o `tvgames`, cria a config com o usuário e a senha do Sunshine,
agenda a API para a TV, libera a porta no firewall (pede administrador só para isso), roda
`doctor`, `scan` e, se você quiser, `sync`. Pode rodar de novo: o que já está pronto é pulado.
Com `-Verificar` ele só mostra o que falta, sem mudar nada. Os passos manuais estão abaixo.

O `tvgames` também roda num PC Windows (Linux continua suportado). Diferenças:

- **Config e cache:** `%APPDATA%\tvgames\config.toml` e `%LOCALAPPDATA%\tvgames\`
  (log em `tvgames.log`). A pasta do perfil já é só do usuário; não há `chmod 600`.
- **Tela:** quem troca a tela no Windows é o próprio Sunshine (Configuration →
  Audio/Video → *Display device*: ativar a tela, torná-la principal, resolução e
  reverter ao sair). `session start|stop` não mexem no layout; `tvgames doctor` lista as
  telas (`\\.\DISPLAY1`, …). `display.mode`, `make_primary` e `move_new_windows` são
  ignorados.
- **Sair com o controle:** o atalho lê os controles por XInput (os do Sunshine são
  Xbox 360 virtuais). XInput não dá o nome do controle, então `device_match` é ignorado
  e qualquer controle conta; `guide` não funciona nesses controles.
- **DualSense direto no PC:** para ter gatilhos adaptativos e vibração háptica, pareie o
  DualSense (ou DualSense Edge) no PC, por USB ou Bluetooth, e não na TV. O stream leva só
  imagem e som, e o jogo vê o controle de verdade. O atalho também lê esses controles, por
  HID e só leitura: Create + Options valem como Select + Start, e o PS vale como `guide`.
- **Encerrar o jogo:** o Sunshine encerra o `launch` sem aviso. O que ficou rodando fora
  dele (jogo da Steam, Big Picture) é fechado pelo `session stop`: primeiro pede para
  fechar a janela e, depois de 10 s, força.
- **Steam:** acha a pasta pelo registro (`SteamPath`), abre com `steam.exe` e acompanha
  o jogo pelos processos que rodam da pasta de instalação dele.
- **Hydra:** jogos `.exe` rodam direto (sem Proton). **Heroic:** `%APPDATA%\heroic` e
  `%LOCALAPPDATA%\Programs\heroic\Heroic.exe`.
- **Emuladores (padrão do `init`):** PCSX2 em `C:\Program Files\PCSX2`, DuckStation em
  `%LOCALAPPDATA%\Programs\DuckStation`, RetroArch em `C:\RetroArch-Win64` (cores
  `.dll`), ROMs em `%USERPROFILE%\Games\Roms\<sistema>`. Mude `command`/`rom_dirs` no
  `config.toml` se estiverem em outro lugar.
- **RetroAchievements:** `cheevos login/apply` configura RetroArch e PCSX2; no DuckStation
  faça o login pelo próprio emulador.

Servidor da API ao entrar no Windows, sem janela (Agendador de Tarefas):

```powershell
schtasks /create /tn tvgames-serve /sc onlogon /rl limited /tr "conhost.exe --headless %USERPROFILE%\.cargo\bin\tvgames.exe serve --bind 0.0.0.0:47900"
```

E libere a porta na rede privada (PowerShell como administrador):

```powershell
New-NetFirewallRule -DisplayName "tvgames serve" -Direction Inbound -Protocol TCP -LocalPort 47900 -Action Allow -Profile Private
```

## `tv-app`

Precisa de JDK 21 e Android SDK (compileSdk 37). Crie `tv-app/local.properties` com
`sdk.dir=<caminho do SDK>` e:

```sh
cd tv-app
./gradlew assembleRelease
adb install -r app/build/outputs/apk/release/app-release.apk
```

O app acha o PC pelo último endereço que funcionou, por `192.168.50.2` ou pelo anúncio
mDNS do Sunshine (`_nvstream._tcp`).

## Segredos

Nada sensível fica no repo: senha do Sunshine, token e Web API Key do RetroAchievements
ficam em `~/.config/tvgames/config.toml` (fora do repo, permissão 600).
