
function Get-Msg([string]$Lang) {
    if ($Lang -eq 'ru') {
        return @{
            NoDotnet   = 'Не найден .NET SDK 10 или новее. Установите его с https://dotnet.microsoft.com/download и запустите установку снова.'
            Step       = 'Шаг {0} из {1}: {2}'
            Packer     = 'упаковщик .fpk (cargo-fossai)'
            Sdk        = 'пакет NuGet FossAi.Sdk (подсказки: русский)'
            Templates  = 'шаблоны проектов (FossAi Console, FossAi WinForms)'
            Docs       = 'документация и ярлыки'
            Done       = 'Готово. Visual Studio / Rider: «Создать проект» - «FossAi». Консоль: dotnet new fossai-winforms -n MyApp'
            DoneNote   = 'Перезапустите Visual Studio / Rider, если они были открыты.'
            UiPrompt   = 'Язык установки и подсказок IntelliSense: 1 - Русский, 2 - English'
            Press      = 'Нажмите Enter для выхода'
            Removed    = 'FossAi SDK удалён.'
            RemStep    = 'Удаление: {0}'
            Pkg        = 'Ваши проекты и ключ разработчика (~\.fossai\dev-key) не тронуты.'
        }
    }
    return @{
        NoDotnet   = '.NET SDK 10 or newer was not found. Install it from https://dotnet.microsoft.com/download and run the installer again.'
        Step       = 'Step {0} of {1}: {2}'
        Packer     = '.fpk packer (cargo-fossai)'
        Sdk        = 'NuGet package FossAi.Sdk (tips: English)'
        Templates  = 'project templates (FossAi Console, FossAi WinForms)'
        Docs       = 'documentation and shortcuts'
        Done       = 'Done. Visual Studio / Rider: New Project - "FossAi". Console: dotnet new fossai-winforms -n MyApp'
        DoneNote   = 'Restart Visual Studio / Rider if they were open.'
        UiPrompt   = 'Language of setup and IntelliSense tips: 1 - Russian, 2 - English'
        Press      = 'Press Enter to exit'
        Removed    = 'FossAi SDK has been removed.'
        RemStep    = 'Removing: {0}'
        Pkg        = 'Your projects and the developer key (~\.fossai\dev-key) were not touched.'
    }
}

# Hide native-command errors: dotnet prints to stderr on harmless conditions.
function Invoke-Quiet([scriptblock]$Block) {
    $old = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try { $out = & $Block 2>&1 | ForEach-Object { "$_" } } catch { $out = @() }
    $ErrorActionPreference = $old
    return $out
}

function Get-NuGetCache {
    if ($env:NUGET_PACKAGES) { return $env:NUGET_PACKAGES }
    return (Join-Path $env:USERPROFILE '.nuget\packages')
}
