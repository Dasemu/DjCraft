<h1 align="center">DjCraft</h1>

<p align="center">Software de DJ de código abierto, de alto rendimiento, para Windows, macOS y Linux — escrito en Rust.</p>

DjCraft es una aplicación de DJ profesional construida desde cero con un objetivo: hacer lo que hacen los
paquetes comerciales, con un motor de audio en tiempo real sin bloqueos, sin telemetría, sin suscripciones
y con un código que se puede leer en una tarde.

DjCraft sigue las convenciones de la familia [ArtCraft](https://getartcraft.com/) de Crafting Apps
(PhotoCraft, SoundCraft y el resto): Rust puro, el mismo layout de repositorio, las reglas comunes de
[`AGENTS.md`](AGENTS.md), el CI compartido de
[craft-common-actions](https://github.com/storytold/craft-common-actions) y la licencia dual
MIT / Apache-2.0.

## Funciones

**Decks (2 o 4)**
- Reproducción a velocidad variable con interpolación Hermite de 4 puntos; rango de tempo ±6/8/10/16/50 %, pitch bend, reverse
- **Key lock** (master tempo) con un time-stretcher WSOLA en tiempo real, más cambio de tonalidad independiente en semitonos
- Scratch con jog wheel o arrastrando la forma de onda, **modo slip**, cuantización
- Cue estilo CDJ, **8 hot cues**, loops manuales y automáticos (1/8 → 32 beats), mitad/doble, re-loop, beat jump
- **Sync**: tempo y fase con el deck master; los decks sincronizados siguen los cambios de tempo del master en vivo
- Forma de onda a color (graves/medios/agudos), vista con zoom y rejilla de beats, vista general, aviso de fin de pista

**Mezclador**
- Trim por canal, EQ aislador de 3 bandas con kill, **filtro DJ** bipolar resonante, fader, PFL
- Crossfader con curvas suave / lineal / corte y asignación A / thru / B por deck
- Bus de auriculares en los canales 3/4 (cualquier interfaz de 4 canales o controladora con tarjeta), mezcla cue/master
- Limitador master, indicador de clip, carga DSP y contador de xruns

**Efectos** — 3 slots por deck + 3 en el master, cambiables sin asignar memoria:
Echo (sincronizado), Flanger, Phaser, Reverb, BitCrusher, Gate (sincronizado), LowPass, HighPass, Distortion

**Sampler** — 12 pads, one-shot o loop, volumen por pad, arrastra pistas desde la biblioteca

**Análisis** — BPM y rejilla de beats automáticos, tonalidad en notación **Camelot**, auto-ganancia por loudness,
forma de onda a color; se ejecuta en segundo plano y en varios hilos mientras pinchas

**Biblioteca** — base de datos SQLite, escaneo de carpetas con lectura de tags (MP3/AAC/FLAC/OGG/WAV/AIFF/Opus),
playlists, historial, valoraciones, búsqueda instantánea, filtros de **tonalidad compatible** y **±BPM**,
arrastrar y soltar en los decks, los cues se guardan por pista. Las carpetas se revisan al arrancar y cada
15 minutos, solo se leen los ficheros que cambian, los que desaparecen se conservan marcados como no
encontrados (desconectar un disco no borra nada) y los ficheros movidos conservan sus cues y listas.
Ver [docs/LIBRARY.md](docs/LIBRARY.md)

**Control** — atajos de teclado completos, **MIDI learn**, mapeos TOML legibles, mapeo genérico de 2 decks incluido

**Grabación** — bus master a WAV de 32 bits flotante, sin afectar nunca a la salida

**Directo** — editor de rejilla con tap tempo, **rejillas de tempo variable** para directos y pistas que
derivan (sync, loops y cuantización siguen los beats reales), **detección de compases** (loops, saltos y
automix caen en línea de compás cuando se conoce el primer tiempo), memory cues y loops guardados con etiquetas y colores,
modos de pad (hot cue, roll, slice, keys, loops guardados)

**Cola y automix** — lista de preparación y automix con transiciones suave, corte, fundido e intercambio de graves.
El automix encuentra los puntos de mezcla de cada pista (salta silencios iniciales y finales, detecta fundidos,
entra en un compás), sincroniza el tempo solo dentro de un margen (incluidos medio y doble tempo), elige pistas
compatibles por tonalidad, tempo y volumen cuando se vacía la cola y reproduce una lista entera con un clic.

**Herramientas de biblioteca** — smart playlists, importación de Rekordbox XML, iTunes XML, crates de Serato
y M3U, y exportación a M3U8

**Streaming en directo** — el bus master a un servidor Icecast en Ogg Vorbis, Ogg Opus o MP3, por TLS si el
servidor lo ofrece, con reconexión y metadatos

**Control por timecode (DVS)** — controla un deck con un vinilo de timecode (modo relativo) o pasa un plato
por el mezclador. El modo absoluto (posición de la aguja) funciona con la señal de timecode propia de DjCraft,
de especificación abierta, que la app (Ajustes) o `djcraft-cli timecode generate` escriben para grabarla o
cortarla; la entrada
puede ir a otra frecuencia de muestreo y con el reloj de otro dispositivo

**Feedback de controladora** — LEDs y vúmetros siguen al software por salida MIDI

**Controladoras HID** — controladoras que hablan HID en vez de MIDI, con mapeos TOML, aprendizaje y salida
de LEDs. De momento solo en Linux; en Windows y macOS la app lo dice en lugar de mostrar una lista vacía.
Ver [docs/HID.md](docs/HID.md)

**Stems** — voz, batería, bajo y resto separados al cargar la pista, con ganancia, mute y solo por stem y
acapella / instrumental con una pulsación, y **efectos por stem**: cada ranura de FX puede actuar solo sobre
los stems elegidos, con un filtro por stem. La separación es procesado de señal, no un modelo neuronal, así
que hay algo de mezcla entre stems. Ver [docs/STEMS.md](docs/STEMS.md)

**Efectos por plugin** — plugins de efecto CLAP en cualquier ranura de FX; si un plugin falla se puentea,
no tumba la app. Ver [docs/PLUGINS.md](docs/PLUGINS.md)

**Decks de vídeo** — carga videoclips (MP4, MOV, MKV, WebM con H.264, VP8, VP9, AV1 o Motion JPEG) en
cualquier deck; la imagen sigue al audio del deck con los cambios de tempo, los loops y el scratch. Un
mezclador de vídeo con transiciones de corte, fundido, cortinilla, por patrón y al beat, claves, texto
superpuesto y letras sincronizadas (`.lrc`) alimenta una segunda ventana de salida.
Ver [docs/VIDEO.md](docs/VIDEO.md)

**Temas y layout** — oscuro, club, claro y para daltonismo incluidos, y los tuyos como ficheros TOML con
recarga en caliente: colores, tamaños y fuentes son tokens. La interfaz escala del 80 % al 200 % y el layout
se adapta a la ventana, de 1024×640 a 4K, plegando filas de los decks tras pestañas cuando falta espacio. Ver [docs/THEMES.md](docs/THEMES.md)

**Accesibilidad** — cada control tiene nombre, rol y valor para lectores de pantalla, se maneja con el
teclado y muestra el foco; los cambios se anuncian. Aún sin probar con un lector de pantalla real. Ver
[docs/ACCESSIBILITY.md](docs/ACCESSIBILITY.md)

**Automatización** — cada acción es un comando registrado: mezclas guionizadas sin interfaz con
`djcraft-cli run`, control de la app por un canal local, o un agente conectado con `djcraft-cli mcp` con
acceso a ficheros limitado a las carpetas que indiques. Ver [docs/automation.md](docs/automation.md)

## Instalación

Binarios para Windows, macOS (Intel y Apple Silicon) y Linux en la página de
[Releases](https://github.com/Dasemu/DjCraft/releases).

### Compilar desde el código

```bash
git clone https://github.com/Dasemu/DjCraft.git
cd DjCraft
cargo build --release
./target/release/djcraft          # la aplicación de escritorio
./target/release/djcraft-cli      # analizar pistas y gestionar la biblioteca sin interfaz
```

Requisitos: Rust 1.95+. En Linux además `libasound2-dev libudev-dev libxkbcommon-dev libwayland-dev libgtk-3-dev`
(nombres de Debian/Ubuntu). Windows y macOS no necesitan nada más que Rust. Ver [docs/development.md](docs/development.md).

```bash
djcraft --add-folder ~/Música           # añade una carpeta a la biblioteca y la analiza
djcraft pista_a.mp3 pista_b.flac        # carga archivos directamente en los decks A y B
```

## Primeros pasos

1. **Settings → Audio**: elige tu interfaz. Con 4 canales tienes pre-escucha por auriculares en los canales 3/4.
2. **Folders → Add music folder**. Las pistas aparecen al instante; BPM, tonalidad y formas de onda se rellenan al terminar el análisis.
3. Doble clic en una pista (o `Enter`) para cargarla en el deck activo; arrastra filas a los decks o a los pads.
4. `Q` / `P` play, `W` / `O` cue, `E` / `I` sync. Pulsa `F1` para ver todos los atajos.
5. Conecta una controladora: **MIDI → device** y usa *MIDI learn* para asignar cualquier control en segundos.

## Arquitectura

Ver [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) (en inglés). Resumen: la interfaz envía comandos al hilo de audio por
una cola lock-free; el hilo de audio publica su estado en atómicos; las pistas son `Arc<Track>` y nunca se liberan
en el callback. Ninguna crate usa `unsafe` y todas tienen tests con señales sintéticas.

## Estado

0.1.0 — el flujo de trabajo de DJ está completo y probado. Mezcla de vídeo, servicios de streaming, separación de
stems y motor de skins están en la [hoja de ruta](ROADMAP.md). Las contribuciones son bienvenidas:
[CONTRIBUTING.md](docs/contributing.md).

## Licencia

MIT OR Apache-2.0, a tu elección ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)). © Los colaboradores de DjCraft.
