# Freegma: guía para sesiones de desarrollo

Herramienta de diseño gratuita tipo Figma, **100% Rust**. Escritorio primero (GPUI); la
integración con agentes de IA (MCP) es la prioridad número uno. Más adelante, versión web.
El usuario habla español; responde en español. Código, comentarios y commits en inglés.

## Reglas de trabajo (acordadas con el usuario)

- Figma Design es la referencia funcional: replicar comportamientos y nombres (los de su
  plugin API), **nunca** su marca, iconos ni assets. Los iconos son SVG propios (`tools.rs`).
- UI profesional y sobria: sin degradados, emojis ni animaciones innecesarias (tema oscuro
  tipo Figma UI3, `fg-app/src/theme.rs`, fuente Inter incluida).
- No dar estimaciones de tiempo en planes; describir por alcance.
- Subagentes: solo Sonnet o Haiku, nunca Opus.
- Opinar y proponer está bienvenido; el usuario decide el alcance.
- Hacer commit al terminar cada bloque de trabajo (rama `main`, con línea Co-Authored-By).
- El usuario prueba la app a mano solo cuando sea realmente necesario; mientras tanto, verificar
  con tests, con el socket en vivo y con capturas (ver "Verificación").

## Arquitectura (decisiones clave)

```
crates/
  fg-model   árbol del documento, ops invertibles, colecciones persistentes (imbl), formato .fgm
  fg-render  render del canvas (Vello CPU) + texto (Parley), sin dependencia de UI
  fg-api     Engine: ÚNICA vía para leer/cambiar el documento (UI, agentes, CLI)
  fg-mcp     servidor MCP (rmcp) con backend en vivo (app) o headless (archivo)
  fg-cli     `fg`: mcp, exec, render, stress
  fg-app     `freegma`: editor GPUI + socket en vivo para agentes
```

- **Una sola puerta:** todo cambio es un `Command` ejecutado por `Engine::execute(cmd, author)`.
  Así los agentes pueden hacer todo lo que hace la UI.
- **Ops invertibles:** `Document::apply` devuelve el inverso. Las transacciones son atómicas y
  un request fallido no cambia nada. El undo es **por autor** (el Ctrl+Z del usuario nunca
  deshace a un agente), y los gestos continuos se fusionan (`execute_merged`).
- **Post-proceso en cada transacción mutante** (orden importante, `fg-api/src/engine.rs`):
  `refit_groups` → `sync_instances` → `relayout`. Los resultados son ops normales:
  deshacibles y visibles para agentes, y el render no necesita saber de auto layout ni
  componentes.
- **Canvas:** lo dibuja nuestro motor (Vello CPU) en tiles de 512 px con zoom cuantizado a
  √2. Un pool de workers recibe snapshots O(1) del documento. Las ediciones invalidan solo los
  tiles afectados (`Document::changed_since`); los tiles "stale" se siguen mostrando hasta
  reemplazarse; las ediciones pequeñas se re-rasterizan en el hilo de UI (presupuesto 6 ms).
  Los workers despiertan la UI por un canal (no hay bucles de frames). GPUI solo dibuja los
  paneles: en Linux no admite incrustar texturas GPU externas.
- **IDs** `client:seq` ("1:23"); por ahora todas las sesiones usan client 1 (un solo escritor).
- **Formato `.fgm`:** JSON con nodos en pre-orden, solo propiedades distintas del default. Si el
  documento usa imágenes, es un zip con `document.json` + `images/<sha1>.<ext>` (solo las usadas).
- **Imágenes:** almacén direccionado por SHA-1 dentro de `Document` (no se borra al editar, para
  que undo funcione). `Paint::Image` como el `ImagePaint` de Figma. fg-render las decodifica una
  vez en una caché global con mipmaps (`fg-render/src/images.rs`).
- **Propiedades:** se definen una vez en el macro `props!` (`fg-model/src/props.rs`), que genera
  `Props`, `PropsPatch` (con inverso) y el JSON schema (los doc comments son las descripciones
  que ven los agentes). Para agregar una propiedad: añadirla ahí y, si aplica solo a ciertos
  tipos, filtrarla en `relevant()` de `fg-api/src/tree.rs`.
- **Componentes:** los hijos de una instancia son nodos reales con `component_source`. Las
  ediciones locales se registran en `overridden`. Los swaps emparejan capas por nombre (los
  overrides sobreviven). Variantes = `COMPONENT_SET` con nombres "prop=valor, …". Las
  propiedades de componente (TEXT/BOOLEAN/INSTANCE_SWAP) se vinculan a capas **por nombre** y
  sus valores son overrides.
- **Auto layout:** nombres del plugin API de Figma (`layout_mode`, `item_spacing`, `padding_*`,
  `primary/counter_axis_align_items`, `layout_sizing_*` FIXED/HUG/FILL, `layout_positioning`).
- **Web futura:** el motor compila a wasm32, y GPUI trae backend web (`cargo check` pasa;
  todavía no se ha ejecutado en un navegador).

Detalle histórico y benchmarks: `docs/phase-0.md` (spike de render) y `docs/phase-1.md`
(núcleo, edición, auto layout, componentes, variantes).

## Comandos

```sh
export PATH=$HOME/.cargo/bin:$PATH        # rustup está instalado por usuario
cargo build --release
cargo test --release --workspace
./target/release/freegma archivo.fgm       # app (FG_LEFT_TAB=assets abre la pestaña Assets)
./target/release/fg exec archivo.fgm '{"command":"get_tree"}'   # headless
./target/release/fg exec --live '{"command":"get_tree"}'        # contra la app abierta
./target/release/fg mcp --live | --file archivo.fgm             # servidor MCP (stdio)
```

## Verificación sin el usuario

- No hay forma de inyectar mouse ni teclado (no hay sudo para ydotool). Las interacciones se
  prueban con tests unitarios (por ejemplo `resize()` y `snap.rs`) y el resto se maneja por el
  socket en vivo (`fg exec --live`, `set_selection`, etc.).
- Capturas: `scripts/dev/capture.sh out.png 1`. Sube la ventana de Freegma por encima de todo
  unos segundos, captura y la minimiza. **No uses** `spectacle -a` a secas: captura la ventana
  activa del usuario. El usuario dio permiso para capturar la app.
- Si la ventana "no se actualiza": revisa si la sesión está bloqueada
  (`loginctl show-session … -p LockedHint`). Con la pantalla bloqueada KWin no entrega frames.
- Cliente MCP de prueba: `python3 -I scripts/dev/mcp_client.py ./target/release/fg mcp --live -- calls.json`.
- Para matar la app de prueba: `pkill -f "^./target/release/freegma "`. El patrón con `^` evita
  matar la propia shell.
- La app no guarda sola. Si la reinicias, pierdes el documento en vivo; reconstruye la escena
  con `fg exec archivo.fgm …`.

## Estado y próximos pasos

Hecho:
- spike de render;
- modelo, API, MCP (en vivo y headless) y CLI;
- texto con Parley e Inter;
- herramientas, handles (también rotados), snapping y guías, selección múltiple;
- copiar, pegar, duplicar, agrupar y Alt+arrastrar;
- panel de propiedades editable y edición de texto en el canvas;
- tiles con workers e invalidación parcial;
- panel de capas virtualizado;
- presencia de agentes;
- auto layout;
- componentes, instancias, variantes y propiedades de componente;
- panel de assets;
- gradientes (lineal, radial, angular, diamante; `gradient_transform` como Figma), efectos
  (sombra exterior/interior, desenfoque de capa) y blend modes, con panel y dropdowns;
- imágenes: `.fgm` zip, fills de imagen (FILL/FIT/CROP/TILE), `create_image`/`add_image`,
  arrastrar archivos, Ctrl+Shift+K y pegar imágenes.

Pendiente (orden propuesto):
1. Herramienta pluma y vectores (redes vectoriales), booleanas, máscaras.
2. Estilos y variables (tokens, modos claro/oscuro), expuestos a agentes.
3. Export SVG/PDF y export de código (CSS/Tailwind), muy útil para agentes.
4. Constraints, layout grids, reglas; auto layout wrap y min/max.
5. Prototipado; multiplayer y servidor; versión web.

Deuda conocida:
- Comando `save` para el modo en vivo (los agentes no pueden guardar el archivo de la app).
- `sync_instances` recorre todo el documento buscando instancias; falta un índice.
- Índice espacial para el culling de tiles.
- Las rotaciones de padres no se consideran al mover o crear dentro de frames rotados.
- `tools/list` del MCP pesa unos 40 KB; se puede recortar (`Paint` y `Effect` ya tienen schema
  escrito a mano; `format: double` y las descripciones repetidas en create/update pesan).
- Efectos: `BACKGROUND_BLUR` se guarda pero no se dibuja (Vello CPU no da acceso al fondo);
  faltan `showShadowBehindNode`, blend mode por efecto y por pintura, y `LINEAR_BURN` se
  aproxima con MULTIPLY. Los filtros de Vello CPU no admiten multihilo: el renderer cae a un
  contexto de un hilo cuando el subárbol tiene efectos.
- Gradientes: falta editar los handles sobre el canvas (el panel solo rota 90°).
- Imágenes: falta editar el recorte (CROP) sobre el canvas; la primera decodificación de una
  imagen grande puede bloquear el hilo de UI si le toca un tile síncrono (precalentar en
  segundo plano); copiar y pegar entre documentos no lleva las imágenes; `fg exec add_image`
  suelto no persiste (las imágenes sin usar no se guardan): usar `create_image` o `batch`.
