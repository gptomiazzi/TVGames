# Devolve a sessão do usuário à tela do PC quando a Área de Trabalho Remota impede
# o Apollo/Sunshine de abrir um jogo.
#
# O servidor abre os jogos com o usuário da sessão do console (a tela física). Com a
# Área de Trabalho Remota em uso, o console fica sem usuário e o log mostra
# "Couldn't run [...]: System: Permission denied". Este script acompanha o log e, só
# nesse caso, leva a sessão de volta ao console, o que encerra a conexão remota. O
# servidor reinicia sozinho com a troca; a segunda tentativa de abrir o jogo funciona.
#
# Vale também depois de fechar a Área de Trabalho Remota: a sessão fica desconectada, e
# o console continua sem usuário.
#
# Com -AoFechar, a sessão volta ao console assim que a Área de Trabalho Remota é fechada
# (ou cai), sem esperar o jogo ser recusado: a primeira tentativa já funciona.
#
# O PC fica DESBLOQUEADO na tela física depois disso.
#
# Roda como SYSTEM por uma tarefa agendada criada pelo setup.ps1, a partir de uma pasta
# que só administradores alteram. -Simular mostra o que faria, sem derrubar nada.

param(
    [string[]]$Logs = @(
        "$env:ProgramFiles\Apollo\config\sunshine.log",
        "$env:ProgramFiles\Sunshine\config\sunshine.log"
    ),
    [switch]$AoFechar,
    [switch]$Simular,
    # Para testes: encerra depois de tantos segundos (0 = nunca).
    [int]$Duracao = 0
)

$ErrorActionPreference = 'Stop'
$padrao = "Couldn't (run|spawn) \[.*\]: System: Permission denied"

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class Sessoes {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct INFO { public int Id; public string Estacao; public int Estado; }
    [DllImport("kernel32.dll")] static extern uint WTSGetActiveConsoleSessionId();
    [DllImport("wtsapi32.dll", CharSet = CharSet.Unicode, EntryPoint = "WTSEnumerateSessionsW", SetLastError = true)]
    static extern bool Enumerar(IntPtr s, int r, int v, out IntPtr p, out int n);
    [DllImport("wtsapi32.dll", CharSet = CharSet.Unicode, EntryPoint = "WTSQuerySessionInformationW", SetLastError = true)]
    static extern bool Consultar(IntPtr s, int id, int classe, out IntPtr p, out int n);
    [DllImport("wtsapi32.dll")] static extern void WTSFreeMemory(IntPtr p);

    static string Usuario(int id) {
        IntPtr p; int n;
        if (!Consultar(IntPtr.Zero, id, 5, out p, out n)) return "";
        try { return Marshal.PtrToStringUni(p) ?? ""; } finally { WTSFreeMemory(p); }
    }
    static bool Remota(int id) {
        IntPtr p; int n;
        if (!Consultar(IntPtr.Zero, id, 16, out p, out n)) return false;
        try { return Marshal.ReadInt16(p) == 2; } finally { WTSFreeMemory(p); }
    }
    // A sessão remota ativa com usuário, ou -1.
    public static int RemotaAtiva() {
        int achada = -1;
        Percorrer((id, estado) => { if (estado == 0 && Remota(id)) achada = id; });
        return achada;
    }
    // Só a sessão que acabou de ser remota: quem usou "Trocar usuário" na tela física
    // também fica desconectado, e ali a senha tem de continuar sendo pedida.
    public static bool FicouFechada(int sessao) {
        uint console = WTSGetActiveConsoleSessionId();
        if (console != 0xFFFFFFFF && Usuario((int)console) != "") return false;
        bool fechada = false;
        Percorrer((id, estado) => { if (id == sessao && estado == 4) fechada = true; });
        return fechada;
    }
    // Sessões remotas ativas com usuário ou, sem nenhuma, as desconectadas (Área de
    // Trabalho Remota fechada). Vazio se alguém já está no console.
    public static int[] Bloqueando() {
        var ids = new List<int>();
        var desconectadas = new List<int>();
        uint console = WTSGetActiveConsoleSessionId();
        if (console != 0xFFFFFFFF && Usuario((int)console) != "") return ids.ToArray();
        Percorrer((id, estado) => {
            if (estado == 0 && Remota(id)) ids.Add(id);
            if (estado == 4) desconectadas.Add(id); // WTSDisconnected
        });
        return (ids.Count > 0 ? ids : desconectadas).ToArray();
    }
    // Chama f(id, estado) para cada sessão com usuário.
    static void Percorrer(Action<int, int> f) {
        IntPtr p; int n;
        if (!Enumerar(IntPtr.Zero, 0, 1, out p, out n)) return;
        try {
            int t = Marshal.SizeOf(typeof(INFO));
            for (int i = 0; i < n; i++) {
                var s = (INFO)Marshal.PtrToStructure(new IntPtr(p.ToInt64() + i * t), typeof(INFO));
                if (Usuario(s.Id) != "") f(s.Id, s.Estado);
            }
        } finally { WTSFreeMemory(p); }
    }
}
'@

function Tamanho($arquivo) {
    if (Test-Path -LiteralPath $arquivo) { (Get-Item -LiteralPath $arquivo).Length } else { 0 }
}

# Texto acrescentado ao log desde $pos. O servidor recria o log ao reiniciar.
function Ler-Novo($arquivo, [ref]$pos) {
    if (-not (Test-Path -LiteralPath $arquivo)) { $pos.Value = 0; return '' }
    $f = [IO.File]::Open($arquivo, 'Open', 'Read', 'ReadWrite, Delete')
    try {
        if ($f.Length -lt $pos.Value) { $pos.Value = 0 }
        [void]$f.Seek($pos.Value, 'Begin')
        # Latin-1: um caractere por byte, para a posição não se perder com acentos.
        $texto = (New-Object IO.StreamReader($f, [Text.Encoding]::GetEncoding(28591), $false)).ReadToEnd()
        # Só linhas completas: o resto fica para a próxima leitura.
        $fim = $texto.LastIndexOf("`n") + 1
        $texto = $texto.Substring(0, $fim)
        $pos.Value += $fim
        return $texto
    } finally { $f.Dispose() }
}

function Liberar-Tela {
    $ids = @([Sessoes]::Bloqueando())
    if ($ids.Count -ne 1) {
        Write-Output "jogo recusado, mas há $($ids.Count) sessões candidatas: nada a fazer"
        return
    }
    # A troca reinicia o servidor: antes, tempo para ele responder a recusa ao Moonlight.
    if (-not $Simular) { Start-Sleep -Seconds 2 }
    Levar-Ao-Console $ids[0]
}

function Levar-Ao-Console($id) {
    if ($Simular) { Write-Output "simulação: levaria a sessão $id ao console"; return }
    & "$env:SystemRoot\System32\tscon.exe" $id /dest:console
    Write-Output "sessão $id levada ao console (tscon saiu com $LASTEXITCODE)"
}

# Começa pelo fim: falhas antigas não contam.
$posicoes = @{}
foreach ($l in $Logs) { $posicoes[$l] = Tamanho $l }

$remota = -1
$fechadaDesde = $null
$inicio = Get-Date
while ($Duracao -eq 0 -or ((Get-Date) - $inicio).TotalSeconds -lt $Duracao) {
    foreach ($l in $Logs) {
        try {
            $pos = $posicoes[$l]
            $novo = Ler-Novo $l ([ref]$pos)
            $posicoes[$l] = $pos
            if ($novo -match $padrao) { Liberar-Tela }
        } catch { Write-Output "erro em ${l}: $_" }
    }
    if ($AoFechar) {
        try {
            $ativa = [Sessoes]::RemotaAtiva()
            if ($ativa -ge 0) {
                $remota = $ativa; $fechadaDesde = $null
            } elseif ($remota -ge 0 -and [Sessoes]::FicouFechada($remota)) {
                # Uma reconexão também passa por aqui, por um instante.
                if (-not $fechadaDesde) { $fechadaDesde = Get-Date }
                elseif (((Get-Date) - $fechadaDesde).TotalSeconds -ge 2) {
                    Levar-Ao-Console $remota
                    $remota = -1; $fechadaDesde = $null
                }
            } else { $remota = -1; $fechadaDesde = $null }
        } catch { Write-Output "erro ao ver as sessões: $_" }
    }
    Start-Sleep -Seconds 1
}
