# TahoeGlass

Dock, barra superior com menus do aplicativo ativo e painel **Applications** inspirados no **macOS Tahoe (Liquid Glass)**, escritos em **Rust nativo** para Windows 10 e 11 (sem WebView pesada).

## Recursos (v0.1.0)
- **Barra superior dinâmica:** lê o nome e os menus reais (`HMENU` Win32) da janela ativa e dispara comandos via `WM_COMMAND`, com fallback inteligente em atalhos (`Arquivo`, `Editar`, `Visualizar`, `Janela`, `Ajuda`) para apps modernos (Chrome, Electron, Edge, UWP).
- **Painel flutuante `Applications` (`Alt+Espaço`):** busca instantânea, categorias em pílula (`Todos`, `Social`, `Criatividade`, `Produtividade`, `Utilitários`, `Outros`) e grade de 7 colunas com apps do Menu Iniciar.
- **Dock inferior em Vidro Líquido:** efeito Acrylic DWM, ampliação no hover, indicador do app ativo, separador, **Downloads** e **Lixeira** dinâmica.
- **Watchdog (`tahoeglass-guard.exe`):** restaura a barra de tarefas do Windows automaticamente se o app fechar ou travar.
- **Atalho de emergência:** `Ctrl+Alt+Shift+F12` devolve a barra do Windows e fecha o TahoeGlass.
- **Personalização total:** `%APPDATA%\TahoeGlass\config.toml` (criado automaticamente na primeira execução). Clique direito na Dock ou no ícone `⚙` da barra para alternar tema claro/escuro, esconder/mostrar a barra do Windows, abrir ou recarregar o `config.toml`.

## Como compilar
O build oficial Windows x64 (MSVC) roda automaticamente no **GitHub Actions** (`.github/workflows/build-windows.yml`) e gera `TahoeGlass-windows-x64.zip`.
