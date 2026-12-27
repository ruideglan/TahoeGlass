# TahoeGlass v0.2.0

Dock e menu bar no estilo **macOS Tahoe (26) / Liquid Glass** para Windows 11, escrito em Rust puro (Win32 + `tiny-skia` + Direct3D 11).

Baseado no projeto open source **[GodrezJr2/MacDock](https://github.com/GodrezJr2/MacDock)** (licença MIT), com pacote de **25 ícones macOS Tahoe** embutido diretamente no executável ([zagnut531/macOS-26-Icons](https://github.com/zagnut531/macOS-26-Icons)).

## O que já vem pronto
- **Menu superior funcional:** app em foco em negrito + `File / Edit / View / Window / Help` enviando atalhos reais (`Ctrl+S`, `Ctrl+Z`, etc.), além de bateria, Wi-Fi, **Spotlight** (`Alt+Espaço`), Central de Controle, relógio/calendário e ícones da bandeja (`^`).
- **Liquid Glass real:** captura ao vivo das janelas atrás da dock com refração nas bordas (Direct3D 11).
- **Pacote de ícones macOS Tahoe embutido:** 25 PNGs 256×256 aplicados automaticamente aos apps principais (Explorador → Finder, Apps, Edge → Safari, Configurações, Terminal, Mail, Mensagens, Fotos, Música, Calculadora, Relógio, Mapas, Loja, Notas, TextEdit, Lembretes, Contatos, Telefone, Câmera/FaceTime, Recorte/Preview, Vídeos, Clima e Gravador). Você também pode trocar qualquer ícone clicando com o botão direito → **Change Icon…** (arquivos extraídos em `%APPDATA%\MacDock\tahoe-icons\`).
- **Barra do Windows oculta por padrão:** funciona como `AppBar` real com hook `WinEvent` para o Explorer não piscar a barra de volta.
- **Recuperação de emergência:** execute `TahoeGlass.exe --restore` para restaurar imediatamente a taskbar original do Windows.
- **Efeito Gênio na GPU (144 Hz)**, prévia ao vivo das janelas, `Alt+Tab` no estilo `Cmd+Tab`, pilha de Downloads e Lixeira.

## Créditos e licença
- Base de código: **MIT License** — copyright original de [GodrezJr2/MacDock](https://github.com/GodrezJr2/MacDock) (ver [LICENSE](LICENSE)).
- Ícones macOS Tahoe: [zagnut531/macOS-26-Icons](https://github.com/zagnut531/macOS-26-Icons).
