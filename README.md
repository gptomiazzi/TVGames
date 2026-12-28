# TVGames

Ponte PC → TV: os jogos do PC (Steam, Heroic, Hydra) e emuladores (PCSX2, DuckStation,
RetroArch para SNES/N64, …) aparecem num app na Android TV. Escolheu o card, o jogo abre
no PC e é transmitido para a TV com o controle Bluetooth da TV.

## Peças

- **Sunshine** ou **Apollo** (PC) + **Moonlight** (TV): streaming e controle. Não fazem parte
  deste repo. Onde este README diz Sunshine, vale também para o Apollo; veja
  [Apollo](#apollo).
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
  janelas novas para ela e atalho **Select + Start + L1 + R1** para sair.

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

### Apollo

O [Apollo](https://github.com/ClassicOldSong/Apollo) é um derivado do Sunshine. A versão
[Apollo Extended](https://github.com/Taveszfito/Apollo-Extended), com o Moonlight Extended
(Windows) no cliente, leva o DualSense inteiro pelo stream (gatilhos adaptativos e vibração
háptica). Para publicar nele, acrescente a seção `[apollo]` ao `config.toml`:

```toml
[sunshine]
url = "https://localhost:47990"
username = "..."
password = "..."

[apollo]
url = "https://localhost:48981"    # painel do Apollo: a "port" dele + 1
username = "..."                   # usuário e senha do painel do Apollo
password = "..."
```

- Vale todo servidor que tiver `password`: um só ou os dois. `tvgames sync` publica em
  todos; `tvgames sync --server apollo`, só nele. Se um estiver fora do ar, o outro é
  atualizado mesmo assim. Antes de tirar um servidor da config, note que os jogos já
  publicados nele continuam lá.
- O atalho de sair fecha o jogo no servidor que abriu a sessão.
- O app da TV usa um servidor: o Sunshine, se estiver na config, ou o Apollo. Para escolher,
  ponha `server = "apollo"` na seção `[tv]` e reinicie o `tvgames serve`.
- O Apollo aceita um login por vez: quando o `tvgames` acessa a API, o painel aberto no
  navegador pede login de novo.
- Cada aparelho pareado começa só podendo ver. Libere abrir jogos e usar o controle no
  painel, na aba do PIN.
- O atalho de sair (**Create + Options + L1 + R1** no DualSense) também lê o DualSense virtual do
  Apollo Extended. O Moonlight Extended 1.2 reserva Create + PS para o Menu Rápido e não envia
  nenhum aperto do Create; por isso, em sessões do Apollo, o `tvgames` age com
  **Options + L1 + R1** segurados por `hold_ms`, com ou sem o Create. Para o Create chegar aos
  jogos, troque o atalho de controle em *Quick Menu shortcuts*, nas configurações do Moonlight.
- Se o stream cair ou for fechado sem o atalho (queda da rede, Ctrl+Alt+Shift+Q, notebook
  fechado), o jogo continua aberto no Apollo: abra-o de novo no Moonlight para continuar.
  Para fechar o jogo, use o atalho de sair ou *Quit App* no Moonlight.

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
  HID e só leitura: Create vale como `select`, Options como `start`, e o PS vale como `guide`.
- **Encerrar o jogo:** o Sunshine encerra o `launch` sem aviso. O que ficou rodando fora
  dele (jogo da Steam, Big Picture) é fechado pelo `session stop`: primeiro pede para
  fechar a janela e, depois de 10 s, força.
- **Área de Trabalho Remota:** Sunshine e Apollo abrem os jogos com o usuário da tela
  física. Com a Área de Trabalho Remota em uso ela fica sem usuário, e o jogo não abre
  ("Failed to start the specified application"). A tarefa opcional `tvgames-liberar-tela`
  acompanha o log do servidor e, quando um jogo é recusado por isso, encerra a conexão
  remota e devolve a sessão à tela. A primeira tentativa falha; espere uns 10 s e abra o jogo
  de novo. Vale também se você só fechou a janela da Área de Trabalho Remota. **O PC fica
  desbloqueado na tela física.** Para instalar ou remover, como administrador: `windows\instalar-liberar-tela.ps1` (com `-Remover`).
  Com `-AoFechar`, a sessão volta à tela assim que a Área de Trabalho Remota é fechada ou cai, e a
  primeira tentativa já funciona; espere uns 15 s depois de fechá-la.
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
