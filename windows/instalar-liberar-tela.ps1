# Instala (ou, com -Remover, remove) a tarefa tvgames-liberar-tela. Precisa de administrador.
#
# A tarefa roda como SYSTEM, por isso o script vai para uma pasta em Arquivos de Programas:
# lá só administradores podem alterá-lo.

# -AoFechar devolve a tela assim que a Área de Trabalho Remota é fechada (veja liberar-tela.ps1).
param([switch]$Remover, [switch]$AoFechar)

$ErrorActionPreference = 'Stop'
$tarefa = 'tvgames-liberar-tela'
$pasta = Join-Path $env:ProgramFiles 'TVGames'
$destino = Join-Path $pasta 'liberar-tela.ps1'

if (Get-ScheduledTask -TaskName $tarefa -ErrorAction SilentlyContinue) {
    Stop-ScheduledTask -TaskName $tarefa
    Unregister-ScheduledTask -TaskName $tarefa -Confirm:$false
}
if ($Remover) {
    if (Test-Path -LiteralPath $destino) { Remove-Item -LiteralPath $destino }
    Write-Host "tarefa $tarefa removida"
    return
}


$powershell = "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe"
$acao = New-ScheduledTaskAction -Execute $powershell -Argument "-NoProfile -NonInteractive -ExecutionPolicy Bypass -File `"$destino`"$(if ($AoFechar) { ' -AoFechar' })"
$gatilho = New-ScheduledTaskTrigger -AtStartup
$conta = New-ScheduledTaskPrincipal -UserId 'S-1-5-18' -LogonType ServiceAccount
$ajustes = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -RestartCount 3 `
    -RestartInterval (New-TimeSpan -Minutes 1) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
Register-ScheduledTask -TaskName $tarefa -Action $acao -Trigger $gatilho -Principal $conta -Settings $ajustes `
    -Description 'TVGames: devolve a sessão à tela do PC quando a Área de Trabalho Remota impede um jogo de abrir.' | Out-Null
# Só depois de registrar: o setup.ps1 usa este arquivo para saber que a tarefa existe.
New-Item -ItemType Directory -Force $pasta | Out-Null
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'liberar-tela.ps1') -Destination $destino -Force
Start-ScheduledTask -TaskName $tarefa
Write-Host "tarefa $tarefa instalada e iniciada"
