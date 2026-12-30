<p align="center">
  <a href="../../README.md">简体中文</a> · <a href="./README.zh-TW.md">繁體中文</a> · <a href="./README.en.md">English</a> · <a href="./README.ja.md">日本語</a> · <a href="./README.ru.md">Русский</a> · <a href="./README.ko.md">한국어</a> · <a href="./README.es.md">Español</a> · <b>Português</b> · <a href="./README.vi.md">Tiếng Việt</a>
</p>

# ArtKit

**ArtKit (铜锣烧工具箱)** é uma caixa de ferramentas de desenho para desktop Windows, criada para ilustradores, autores de quadrinhos e entusiastas de pintura digital.

Reúne em um só aplicativo a seleção de cores, o ajuste de cores, a busca de referências e o gerenciamento de materiais usados com frequência ao desenhar, reduzindo a necessidade de alternar entre vários programas. As funções são instaladas conforme a necessidade e podem ser ativadas, desativadas ou desinstaladas a qualquer momento.

## Principais recursos

| Recurso | O que faz |
| --- | --- |
| **Conta-gotas** | Lupa para capturar cores da tela, área de trabalho profissional de ajuste de cores, paletas e histórico, favoritos e ferramentas de harmonia e contraste de cores |
| **Busca de referências** | Busca on-line de imagens de referência em várias fontes, com filtro por fonte, pré-visualização detalhada, favoritos com um clique ou envio para a tela / biblioteca de materiais |
| **Tela de referências** | Coloque várias referências em uma tela independente, arraste e redimensione livremente, ajuste a opacidade, mantenha sempre visível e salve automaticamente |
| **Biblioteca de materiais** | Gerenciamento local de materiais de referência com categorias, tags, favoritos, busca e ordenação, organização em lote e pré-visualização ampliada |

### Conta-gotas

- Captura de cor na tela: abra a lupa com um atalho e capture a cor dos pixels realmente exibidos; suporta vários monitores e DPI alto.
- Área de trabalho de cores: roda de cores, barra de matiz, controle de brilho, RGB / HSL / HSV / CMYK e mais, com paletas, gradientes, histórico, favoritos e desfazer/refazer.
- Sincronização de cores: troque cores com Photoshop, Clip Studio Paint, 优动漫 PAINT, SAI2, Krita, 画世界 Pro e outros programas; também é possível abrir o painel de cores automaticamente ao iniciar seu programa de desenho.
- Outros: cópia rápida de HEX / RGB, atalhos globais personalizáveis, marcadores de cor e integração com plugins.

O suporte à sincronização varia conforme o programa e a versão. Quando não é possível gravar diretamente, o aplicativo recorre à cópia do valor HEX ou mantém a cor original.

### Busca de referências

- Pesquise referências de várias fontes em uma única janela; os resultados aparecem como cartões em cascata e podem ser filtrados por proporção, tamanho, cor etc.
- Os detalhes da imagem mostram o original, o autor, a fonte e a licença, com opções de favoritar, baixar ou enviar para a tela de referências / biblioteca de materiais.

### Tela de referências

- Tela independente para imagens de referência: aceita imagens locais, arrastar e soltar e colar.
- Posicionamento livre, redimensionamento, opacidade e sempre visível; o layout é salvo automaticamente.

### Biblioteca de materiais

- Biblioteca local de referências com categorias em vários níveis, tags, favoritos e avaliações.
- Busca, filtros, ordenação, visualização em grade / cascata / imagem ampliada e operações em lote.

## Idiomas suportados

简体中文、繁體中文、English、日本語、Русский、한국어、Español、Português、Tiếng Việt.

O instalador detecta automaticamente o idioma do sistema e escolhe o idioma de interface adequado.

## Instalação e uso

1. Execute o instalador `ArtKit-Setup-1.0.0.exe`.
2. Siga o assistente para escolher os recursos e o local de instalação.
3. Inicie o ArtKit e abra o recurso correspondente em «Minhas ferramentas».

Requisitos: Windows 10 (1809 ou superior) ou Windows 11; no Windows 10 pode ser necessário instalar o WebView2 Runtime (o Windows 11 normalmente já o inclui).

## Dados e privacidade

- O ArtKit é um aplicativo de desktop local; o histórico de cores, as paletas, as referências e a biblioteca de materiais ficam salvos neste computador.
- O conteúdo da tela e os arquivos de desenho não são enviados.
- A busca de referências requer conexão com a internet; as API Keys de fontes externas ficam salvas apenas localmente.
- A captura de cor lê os pixels finais exibidos na tela, e não as cores das camadas dentro do programa de desenho; tela cheia exclusiva, conteúdo protegido por DRM ou telas HDR / de gama ampla podem causar desvios.

## Observações

- O software ainda não possui assinatura de código; o Windows SmartScreen pode exibir «Editor desconhecido». Após confirmar a origem, escolha «Executar mesmo assim».
- A sincronização de cores exige que o programa de desenho correspondente esteja aberto; o suporte varia conforme a versão. Se falhar, use a cópia do valor HEX.
- Os direitos autorais e as licenças das referências pertencem aos autores e às plataformas de origem; verifique o escopo da licença antes de usar.

## Feedback e contato

- E-mail: lianjingup@outlook.com
- Grupo QQ: 1134997677
- Relatar problemas: [GitHub Issues](https://github.com/4647luo/ArtKit/issues)
- Afdian: https://ifdian.net/a/ArtKit (doação para apoiar o projeto)
- Ko-fi: https://ko-fi.com/artkit100 (doação para apoiar o projeto)

Se o ArtKit for útil para você, considere apoiar o projeto pelo próprio aplicativo.

## Desenvolvimento e compilação

Requisitos: Rust stable (MSVC), Node.js 20+, Visual Studio 2022 Build Tools, WebView2 Runtime.

```powershell
npm install
npm run build:release
```

Mais documentação técnica em [`docs/`](../).
