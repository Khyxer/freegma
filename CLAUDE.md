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
  fg-library biblioteca local de archivos (drafts, proyectos, papelera, favoritos, recientes, miniaturas)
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
- **Vectores:** `VECTOR` con `vector_paths` (datos SVG + `winding_rule`, como Figma). Invariante: el
  bbox exacto de los paths es (0,0,width,height). `normalize_vectors` (post-proceso, corre antes y
  después de `relayout`) hace que el box siga a los paths cuando se cambian los paths, y que los
  paths se escalen cuando cambia el box. Los paths se escriben redondeados a 0,001 px (tolerancia
  0,01 para no reescalar en cada edición). `fg_render::cpu::outline(node)` da el contorno de
  cualquier nodo (sirve para booleanas, máscaras, etc.).
- **Booleanas:** `BOOLEAN_OPERATION` es un contenedor (refit como GROUP) cuyos hijos solo aportan
  forma; se pinta con sus propios fills/strokes (al crearla copia los de la capa de abajo).
  `fg-render/src/boolean.rs` combina con `linesweeper` (conserva curvas) y cachea por huella de
  la geometría de entrada; la salida se rellena con even-odd. Hijos permitidos: formas, vectores,
  texto (ignorado por ahora), grupos y booleanas (`check_parent` en `document.rs`).
- **Máscaras:** `is_mask` en una capa recorta a sus hermanos de encima (hasta el final del padre)
  con su contorno, y la máscara no se dibuja. Es máscara de contorno (no alfa). Ctrl+Alt+M crea un
  "Mask group" con la capa de abajo como máscara. Aplanar (`flatten_nodes`, Ctrl+E) usa `SetKind` y
  conserva el id.
- **Auto layout:** nombres del plugin API de Figma (`layout_mode`, `item_spacing`, `padding_*`,
  `primary/counter_axis_align_items`, `layout_sizing_*` FIXED/HUG/FILL, `layout_positioning`).
- **Constraints y layout** (`fg-api/src/engine.rs`): `constraints` (MIN/MAX/CENTER/STRETCH/SCALE por
  eje) se aplican en `resize_children` cuando `update_nodes` cambia el tamaño de un frame (recursivo;
  dentro de grupos todo escala; el texto con STRETCH pasa a HEIGHT y se re-mide). En instancias
  redimensionadas lo hace `sync_props`: mapea x/y/w/h del componente por las constraints (no son
  overrides). `layout_frame` hace wrap (solo HORIZONTAL con ancho fijo/fill; FILL se parte en su
  min_width), `counter_axis_spacing` entre filas, `counter_axis_align_content` y min/max (también
  reparte FILL respetando límites, `share_fill`). `layout_grids` (columnas/filas/grid, como el
  `LayoutGrid` de Figma; `LayoutGrid::bands`) se dibujan como overlay de la UI
  (`fg-app/src/layout_ui.rs`, Ctrl+Shift+4), no en el render. Panel: secciones Constraints, Layout
  grid (campos `grid:<i>:<campo>`), wrap/min/max en Auto layout y "Variables" (vincular cualquier
  propiedad numérica/booleana/texto/color en dos pasos).
- **Edición de vectores (varios puntos):** `VectorEdit.selected` es un `Vec<PointRef>`; Shift+clic,
  marquesina (`Drag::VectorMarquee`), Ctrl+A, mover/borrar/flechas sobre todos (`move_anchors`,
  `delete_anchors`); Ctrl+arrastrar un segmento lo dobla (`bend_segment`). Doble clic o Enter sobre
  RECTANGLE/ELLIPSE lo aplana y entra a editar (`enter_vector_edit`). La pluma sobre un extremo de un
  subpath abierto lo continúa (`vector_edit::begin_continue`, `PenTarget`; si se continúa desde el
  primer punto se sostiene invertido); P dentro de la edición y clic en vacío abre un subpath nuevo.
  Alt rompe la simetría del tirador. Snap de anclas/pluma a las otras anclas (`anchor_targets`) y a
  los hermanos; Ctrl lo desactiva.
- **Exportación e importación:** `fg-render/src/svg.rs` exporta un nodo o página a SVG espejando
  `cpu.rs` (texto como contornos de glifos con Parley + skrifa, efectos como un `<filter>` por nodo,
  clipPath para frames y máscaras); `pdf.rs` convierte ese SVG con svg2pdf (solo nativo);
  `export.rs::export_file` hace PNG/JPG/SVG/PDF. `export_settings` (`fg-model/src/export.rs`,
  `ExportConstraintType` SCALE/WIDTH/HEIGHT) se guarda en el .fgm y la edita el panel Export. Comandos
  `export_nodes`, `import_svg` (usvg; hornea las transformaciones en los paths, clipPath → capa
  máscara, blur/sombra → efectos) y `get_css` (CSS o Tailwind), en `fg-api/src/io.rs`,
  `svg_import.rs` y `css.rs`. Sección "Code" del panel (`inspect.rs`). Pegar `<svg…` o soltar .svg importa.
  `fg render doc out.svg|pdf|jpg` en la CLI.
- **Edición de pinturas en el canvas:** matemática pura en `fg-app/src/paint_edit.rs` (handles de
  degradado ⇄ `gradient_transform`, stops, marco de recorte ⇄ `image_transform`); pegamento en
  `paint_edit_ui.rs` (`PaintEdit`, `Drag::Paint`) y `canvas::paint_paint_edit`. Se entra con el botón de
  editar de la fila Fill/Stroke (degradados e imágenes en CROP); Esc, clic fuera o cambiar la selección
  sale. Cada arrastre es un paso de undo (`run_merged`), recalculado desde la pintura inicial. Clic en
  la línea añade un stop, Supr borra el seleccionado (mínimo 2); en recorte, Shift = libre.
- **Biblioteca de archivos y pestañas (como el file browser de Figma, pero local):** `fg-library` (sin
  UI, con tests) gestiona `~/Freegma/` (o `$FG_LIBRARY`): `Drafts/`, `Projects/<proyecto>/`, carpetas
  externas vinculadas, `.freegma/library.json` (favoritos, recientes, vinculadas, registros de la
  papelera), `.freegma/trash/<id>/` (restaurable) y `.freegma/thumbnails/` (caché por ruta + mtime).
  La ventana es un `Workspace` (`fg-app/src/workspace.rs`): pestaña Home (`home.rs`, el file browser:
  Recents, Drafts, All projects, Trash, Starred, Projects, búsqueda, cuadrícula/lista, menús) + una
  pestaña por archivo. El editor pide cosas al workspace con `EditorEvent` (Open, NewFile, OpenDialog,
  CloseTab, SwitchTab, GoHome, Saved). Los archivos de la biblioteca se guardan solos (`autosave`: tras
  1 s sin cambios, en segundo plano); los de fuera siguen con Ctrl+S. Tras cada guardado se regenera la
  miniatura. Ctrl+N crea en Drafts y abre pestaña, Ctrl+W cierra, Ctrl+Tab cambia. Las pestañas se
  reordenan arrastrando (`TabDrag`, `moved_index`) y tienen menú (cerrar, cerrar las demás, mover a
  ventana nueva). "Link folder…" (botón de enlace junto a Projects y en All projects) vincula una
  carpeta externa como proyecto; "Remove linked folder" la desvincula. Agentes: herramienta MCP `files`
  (list/open/create/create_project/rename/duplicate/move/trash/restore/star/link) en
  `fg-mcp/src/files.rs`, y el comando `open_file` (lo atienden la app, que abre pestaña, o el servidor
  headless, que cambia de archivo). Los recientes del menú File salen de la biblioteca (`recent.rs`).
- **Varias ventanas:** cada ventana es un `Workspace`; lo compartido vive en el global `Windows`
  (`workspace.rs`): la biblioteca (`Rc<RefCell<Library>>`), la lista de ventanas, la última enfocada
  (`observe_window_activation`) y el socket en vivo (uno por app, `live::start(&mut App)`; los comandos
  van a la pestaña activa de la última ventana enfocada; con la Home visible dan error). Ctrl+Shift+N
  abre ventana, "Open in new window" en el menú de archivos, "Move to new window" en el de pestañas (el
  `Entity<Editor>` se muda tal cual: conserva undo, selección y cámara). Abrir un archivo que ya está en
  otra ventana trae esa ventana al frente. Cerrar una ventana guarda los archivos de la biblioteca,
  pregunta por los de fuera y la app sale al cerrar la última.
- **Reglas y guías** (`fg-app/src/rulers.rs`): `guides` es una propiedad de la página (`Guide{axis X|Y,
  offset}` como Figma). Shift+R muestra las reglas (`FG_RULERS=1` al arrancar); arrastrar desde una
  regla crea una guía, arrastrar una guía la mueve, soltarla sobre la regla o fuera la borra (todo es
  `update_nodes` sobre la página, deshacible). El snapping las usa como rects con NaN en el eje
  cruzado (NaN nunca gana en `snap::best`).
- **Páginas y navegación:** `duplicate_nodes` acepta una página (copia "<nombre> copy" justo después,
  pasa a ser la actual; las instancias siguen apuntando a los componentes originales). Reordenar
  páginas = `move_nodes` con `parent: "0:0"`. Lógica pura de navegación en `fg-app/src/nav.rs` (rango
  con Shift en filas visibles, Tab/Shift+Tab entre hermanos, Enter hijos, Shift+Enter o `\` padre,
  Ctrl+A = hermanos de la selección). El panel hace scroll a la selección y autoscroll al arrastrar.
- **Comando `save`:** en vivo lo atiende la app (`recent.rs::save_for_agent`; con `path` = "Guardar
  como"); headless escribe el archivo. No vale dentro de `batch`. Archivos recientes en
  `~/.local/share/freegma/recent.json`; botón "File" arriba del panel izquierdo (`context_menu::file_menu`).
- **Web futura:** el motor compila a wasm32, y GPUI trae backend web (`cargo check` pasa;
  todavía no se ha ejecutado en un navegador).

- **Acciones del editor** (`fg-app/src/actions.rs`): enum `Action` con etiqueta, atajo
  (`keys()`, única fuente de los atajos con modificadores), disponibilidad y `perform()`. El
  teclado (`on_key` → `Action::from_keys`) y los menús contextuales (`context_menu.rs`) las usan;
  una paleta de comandos o menú de app futuro también debería. Las teclas sueltas (herramientas,
  flechas, Enter, Esc, espacio) siguen en `on_key`.
- **`PropsPatch` y null:** un campo presente es un cambio aunque sea `null` (`present()` en
  `props.rs`); en propiedades `Option` (line_height, radios por esquina) `null` = automático.
- **`move_nodes`:** `index` cuenta entre los *otros* hijos del padre (vale para varias capas);
  `keep_position` conserva la posición en la página (lo usa el panel de capas).

- **Texto:** fontique carga las fuentes del sistema (más Inter incluida). `fg_render::text::list_fonts()`
  escanea una vez (OnceLock; la app lo precalienta en un hilo) y alimenta `list_fonts`, el selector y
  `missing_font` en `get_tree`. Estilos mixtos: `text_style_ranges` (índices de **carácter**, fin
  exclusivo, ordenados y sin solaparse; solo lo que difiere de la capa). Lógica pura en
  `fg-model/src/text_style.rs` (`set_range_style`, `range_style` con "Mixed", `normalize`,
  `adjust_for_edit`). Al cambiar `characters` sin rangos en el mismo patch, el engine (`text_patch`)
  ajusta los rangos con un diff por carácter (lo insertado hereda el estilo del carácter anterior,
  o del siguiente al inicio) y renombra la capa si seguía llamándose como su contenido (como
  Figma). `set_text_style` sin start/end cambia la capa y quita esos campos de los rangos. En el
  render cada rango con fills propios usa su brush (`TextLayout = Layout<u32>`); `text_case` se aplica
  carácter a carácter conservando la longitud en bytes (los offsets del editor siguen valiendo).
  `paragraph_indent` usa la sangría de Parley (`each_line`). `paragraph_spacing` no existe en Parley:
  `text::LineShifts` desplaza cada línea por los párrafos anteriores; el render, `measure` y el
  editor (`text_edit.rs`: `to_layout` para clics, `line`/`at` para caret y selección) pasan por ahí.
  Estilo pendiente: con el cursor sin selección, Ctrl+B o el panel guardan `TextEdit::pending`, y
  lo siguiente que se escribe lo recibe en el mismo `batch` (se borra al mover el cursor).
- **Estilos y variables** (`fg-model/src/assets.rs`, `fg-api/src/assets.rs`): no son nodos; viven en
  `Document::assets` (mismo espacio de ids) y cambian con `Op::SetAsset` (deshacible). Colecciones con
  modos (`mode_id` = id asignado), variables COLOR/FLOAT/STRING/BOOLEAN con valor por modo o alias
  `{"alias": id}`, estilos PAINT/TEXT/EFFECT. Las capas los referencian con `fill_style_id`,
  `stroke_style_id`, `effect_style_id`, `text_style_id`, `bound_variables` ({"fills.0": var,
  "item_spacing": var}) y `explicit_variable_modes` (colección → modo, heredado por los hijos). El
  post-proceso `resolve_bindings` (antes de `refit_groups` y otra vez tras `sync_instances`, para que
  cada instancia resuelva en su modo) escribe los valores resueltos como ops normales: el render no
  sabe nada de esto. Revisa todo el documento si cambió un asset; si no, los subárboles tocados.
  Asignar una propiedad directamente desvincula el estilo/variable (`detach_bindings` en
  `update_nodes`), como Figma. Comandos "upsert" para ahorrar esquema: `set_variable_collection`,
  `set_variables`, `set_styles` (con `from_node`), más `list_variables`, `list_styles`,
  `delete_assets` (las capas conservan el valor; los alias a borradas pasan a literal), `bind_variable`.
  Los nombres de colecciones/modos/variables/estilos valen donde se espera un id (salvo en los
  `*_style_id`, que son ids). UI en `fg-app/src/styles_ui.rs`: botón de estilos (cuatro puntos) en
  Fill/Stroke/Effects/Text (aplicar estilo, vincular variable de color, "Create style from this");
  con estilo aplicado la sección muestra solo la fila del estilo (nombre editable + desvincular);
  pintura vinculada = pastilla con el nombre de la variable; sin selección: modos de la página,
  "Local variables" (abre la tabla) y listas de estilos (nombre, hex o tamaño, borrar); frames:
  sección "Variable modes"; tabla de variables (`variables_modal`, sobre el canvas): colecciones,
  modos (renombrar, añadir, quitar), valores por modo (`=nombre` crea un alias). Claves de campos
  `style:`, `var:`, `coll:`, `mode:` → `apply_asset_field`.
- **Selección en el canvas (como Figma):** los frames/componentes/sets de primer nivel son
  "transparentes": el clic elige el hijo directo; el frame se elige por su etiqueta de nombre, desde
  el panel de capas o si está vacío. Si el frame ya está seleccionado, arrastrar su área vacía lo
  mueve. Pellizco del touchpad = zoom (`on_pinch`; Wayland da escala absoluta, se acumula en
  `pinch_scale`).
- **Esquemas MCP:** las descripciones que ven los agentes salen de los doc comments (`props!`,
  `commands.rs`). `Paint`, `Effect`, `NodeSpec` y `UpdateSpec` tienen `JsonSchema` escrito a mano
  para que sea compacto; `UpdateSpec` no repite las propiedades (remite a create_nodes) y
  `fg-mcp/src/schema.rs` compacta todas las tools (quita `format`/`title`/`$schema` y cotas de enteros,
  `[T, null]` → `T`, `anyOf [X, null]` → `X`, `oneOf` de constantes con descripción → un `enum` con las
  notas, inlinea `$defs` usados una vez; ojo: requiere `#[tool_handler(router = self.tool_router)]`, el
  default de rmcp reconstruye el router sin compactar). Las descripciones de `props!` son cortas a
  propósito (nada de "Text only:", ni repetir lo que dice el nombre). Al agregar campos, revisa el tamaño
  con `scripts/dev/mcp_client.py` (línea "tools/list size"; ~44 KB hoy, `create_nodes` ~14,5 KB).

## Mapa rápido de archivos

- Propiedades nuevas: `fg-model/src/props.rs` (`props!`) + `relevant()` en `fg-api/src/tree.rs` +
  forma compacta del outline (`compact_typed` en `tree.rs`) si es un objeto.
- Comandos nuevos: struct de params y variante en `fg-api/src/commands.rs` (`Command`,
  `is_mutation`, `name`, lista de `batch_commands_schema`), lógica en `run()` de
  `fg-api/src/engine.rs`, tool en `fg-mcp/src/lib.rs`, nota en `AGENT_GUIDE` (`fg-api/src/lib.rs`).
- Tipos de nodo nuevos: `NodeKind` en `fg-model/src/lib.rs` (+ `check_parent` en `document.rs`,
  `outline()` en `fg-render/src/cpu.rs`, glifo en `fg-app/src/panels.rs`).
- Render: `fg-render/src/cpu.rs` (`draw_node` → efectos/blend; `draw_content` → fills, sombras
  interiores, hijos con máscaras, texto, trazos; `draw_paint` → sólido/gradiente/imagen).
- Panel de estilos (pinturas, efectos, blend, dropdown genérico): `fg-app/src/style_panel.rs`.
  Widgets comunes de paneles (section, header, labeled, botones, Tooltip): `widgets.rs`.
  Panel izquierdo (páginas y capas, renombrar, arrastrar): `layers.rs`. Archivo/export: `file_ops.rs`.
  Atajos y acciones: `actions.rs`; menús contextuales: `context_menu.rs`.
  Campos de texto: `Editor::field(key)` + `apply_field` / `apply_style_field` en `editor.rs`.
- Interacción del canvas: `on_mouse_down/move/up` y `on_key` en `fg-app/src/editor.rs`; overlays en
  `fg-app/src/canvas.rs`. Importar imágenes: `fg-app/src/image_import.rs`. Pluma: `pen.rs`.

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
- nodo VECTOR (paths SVG, normalización box/paths), stroke cap/join/guiones;
- booleanas (unión, resta, intersección, exclusión), aplanar (Ctrl+E), máscaras (Ctrl+Alt+M);
- herramienta pluma (P): lógica pura en `fg-app/src/pen.rs` (testeada), vista previa en
  `canvas::paint_pen`; al terminar crea un VECTOR con `create_nodes` en el frame del primer punto;
- imágenes: `.fgm` zip, fills de imagen (FILL/FIT/CROP/TILE), `create_image`/`add_image`,
  arrastrar archivos, Ctrl+Shift+K y pegar imágenes;
- edición de puntos de vectores: lógica pura en `fg-app/src/vector_edit.rs` (testeada). Doble clic
  o Enter sobre un VECTOR entra; Esc/Enter o clic fuera sale. Arrastrar anclas/handles (Alt rompe
  la simetría, Shift restringe), clic en un segmento lo divide, doble clic en un ancla alterna
  esquina/suave, Supr borra el ancla (si no quedan puntos borra la capa), flechas la mueven. Las
  anclas no se cachean: se leen del documento en coordenadas de página en cada uso, y se escriben
  con el `page_transform` actual (así `normalize_vectors` puede mover el box sin romper nada);
- archivo y exportación (`fg-app/src/file_ops.rs`): Ctrl+N/O/S/Shift+S con diálogos del sistema,
  aviso de cambios sin guardar (también al cerrar la ventana), guardado atómico (tmp + rename),
  copia de recuperación cada 20 s en `~/.local/share/freegma/recovery/` que se carga sola al abrir
  si es más nueva que el archivo, panel Export (escala 0,5x–4x, PNG; selección o página) con
  Ctrl+Shift+E, y Ctrl+Shift+C copia como PNG. El render del export va en un hilo de fondo;
- panel de capas: renombrar (doble clic o Ctrl+R, también páginas), bloquear y ocultar con iconos,
  arrastrar (zonas encima/dentro/debajo; soltar en una página mueve las capas allí), "+" crea
  página, menú de página (renombrar, borrar; no se puede borrar la última);
- menú contextual (canvas, capas, páginas); orden (Ctrl+[ ], Ctrl+Shift+[ ]), ocultar/bloquear
  (Ctrl+Shift+H/L), Shift+1 encuadra la página y Shift+2 la selección;
- alinear y distribuir (barra arriba del panel de propiedades, Alt+A/H/D/W/V/S, Alt+Shift+H/V),
  comandos `align_nodes`, `distribute_nodes`, `reorder_nodes` (también para agentes);
- clic en el canvas como Figma (hijos de frames de primer nivel, etiqueta del frame) y zoom con
  pellizco del touchpad (corregido tras la prueba a mano del 2026-12-07);
- texto: fuentes del sistema (`list_fonts`, selector con búsqueda, desplegable de estilo con los
  pesos disponibles + cursiva, aviso de fuente que falta), `italic`, `text_decoration`, `text_case`,
  estilos mixtos por rango (`set_text_style`, `text_style_ranges`, también `line_height`: null = auto), panel que aplica a la selección
  dentro del texto (fuente, estilo, tamaño, espaciado, decoración, caso y relleno) y Ctrl+B/I/U y
  Ctrl+Shift+X al editar (sin selección dejan un estilo pendiente para lo que se escriba); las capas
  de texto se nombran por su contenido; `paragraph_spacing` y `paragraph_indent` (panel: ¶ y ⇥);
- radios por esquina (`top_left_radius`… null = `corner_radius`; escribir `corner_radius` los
  reinicia), con campos en el panel ("Mixed" cuando difieren).

Progreso hacia "diseño funcional de uso diario" (sin prototipado ni multiplayer): **~88 %**
(estimación ponderada por uso diario, actualizada el 2026-12-07; era ~55 % antes del punto 1):

| Área (peso) | Estado |
|---|---|
| Canvas, navegación, selección, snapping (10) | ~85 % |
| Componentes y variantes (10) | ~85 % |
| Formas, vectores, pluma, booleanas, máscaras (10) | ~90 % (falta prueba a mano) |
| Rellenos, gradientes, efectos, imágenes (10) | ~90 % (falta prueba a mano; BACKGROUND_BLUR) |
| Panel de capas y páginas (8) | ~92 % (falta prueba a mano; sin ←/→ para plegar) |
| Auto layout (8) | ~90 % (falta prueba a mano; wrap vertical no existe en Figma tampoco) |
| Alinear, radios por esquina, constraints (8) | ~85 % (falta prueba a mano; constraints sin indicador en el canvas) |
| Archivos y exportación (8) | ~90 % (falta prueba a mano; import de texto como vectores) |
| Pulido: menús, atajos, rendimiento, pruebas a mano (4) | ~60 % |
| Texto (10) | ~82 % (faltan listas) |
| Estilos y variables (10) | ~90 % (falta prueba a mano; estilos de pintura sin variables, sin scopes) |
| Grids, reglas y guías (4) | ~90 % (falta prueba a mano; guías solo de página, no de frame) |

**Próxima sesión: empezar aquí.**
1. Pedir al usuario la prueba a mano de lo que sigue sin probar en pantalla:
   - del bloque 1: arrastrar capas en el panel (encima/dentro/debajo, sobre una página), menú de clic
     derecho, barra de alinear/distribuir, renombrar, radios por esquina, diálogos de archivo;
   - el clic en frames (hijos directos, etiqueta del nombre, arrastrar un frame seleccionado) y el
     pellizco del touchpad;
   - texto: selector de fuentes (buscar, Enter elige la primera), desplegable de estilo, seleccionar
     parte del texto en el canvas y cambiar fuente/tamaño/color/decoración/caso desde el panel,
     Ctrl+B/I/U, y que al escribir los rangos se muevan bien.
   - estilos y variables (todo sin ver en pantalla): botón de estilos en Fill/Stroke/Effects/Text,
     crear estilo desde la capa, desvincular, listas sin selección, tabla de variables (Local
     variables → Open variables), modos de página y de frame; párrafo (¶, ⇥) y estilo pendiente;
     sección "Variables" (icono hexágono → propiedad → variable); sin selección, clic en el icono "Ag"
     o de efecto de un estilo lo despliega para editar todos sus valores.
   - layout: constraints al redimensionar un frame, wrap/row gap/min-max en Auto layout, sección
     Layout grid y su dibujo (Ctrl+Shift+4 los oculta); reglas (Shift+R) y guías (crear, mover, borrar).
   - vectores: doble clic en rectángulo/elipse, Shift+clic y marquesina de anclas, Ctrl+A, flechas,
     borrar varias, P sobre un extremo para continuar, Alt al crear puntos, Ctrl+arrastrar un segmento.
   - pinturas: botón de editar en filas de degradado (handles, stops: añadir, arrastrar, Supr) y de
     imagen en CROP (mover, escalar, Shift).
   - exportación: panel Export (filas de export_settings, "+", formatos, carpeta con varias), sección
     Code (CSS/TW, copiar), pegar texto SVG y soltar archivos .svg.
   - **varias ventanas y pestañas** (nuevo): Ctrl+Shift+N (desde la Home y desde un archivo), arrastrar
     pestañas para reordenar (también al hueco del final), clic derecho en una pestaña (cerrar, cerrar las
     demás, mover a ventana nueva), "Open in new window" en el menú de un archivo, abrir en una ventana un
     archivo que está en otra (debe saltar a esa), cerrar ventanas (sale al cerrar la última), que el
     socket siga a la ventana enfocada; "Link folder…" (botón de enlace junto a Projects, botón en All
     projects) y "Remove linked folder".
   - **file browser y pestañas** (lo más importante): `freegma` sin argumentos abre la Home; crear
     archivo, abrir (doble clic, Ctrl+clic = pestaña nueva), renombrar (F2), duplicar, mover a proyecto
     (menú y arrastrando a la barra lateral), favoritos, papelera (restaurar, borrar, vaciar), crear/
     renombrar/borrar proyectos, búsqueda, cuadrícula/lista, ordenar, miniaturas; pestañas (cerrar con ×
     o clic central, Ctrl+W, Ctrl+Tab, "+"), guardado automático y aviso al cerrar con archivos de fuera.
   - páginas y capas: duplicar página (menú), arrastrar páginas, Shift/Ctrl+clic en capas, Alt+clic en
     la flecha, scroll a la selección, autoscroll, Tab/Shift+Tab/Enter/Shift+Enter/`\`, Ctrl+A; botón
     File (recientes) y `fg exec --live '{"command":"save"}'`.
   Corregir lo que falle antes de seguir.
2. Lo que falta: ver "Deuda conocida" (listas de texto, line_height por rango, export SVG/PDF si no
   está fusionado, etc.).
   (Las listas de texto quedan pendientes: Parley solo tiene una sangría por layout.)

Hoja de ruta a 100 % (en orden):
1. ~~Lo básico del día a día~~ (hecho el 2026-12-07, falta prueba a mano). Multi-ventana hecha el
   2026-12-07 (falta prueba a mano).
2. ~~Texto: fuentes del sistema, estilos mixtos, decoración/caso~~ (hecho el 2026-12-07, falta prueba
   a mano). paragraph_spacing/indent y estilo pendiente hechos. Pendiente: listas.
3. Estilos y variables (tokens, modos claro/oscuro), expuestos a agentes.
4. ~~Constraints, layout grids, reglas y guías, auto layout wrap y min/max~~ (hecho el 2026-12-07).
5. ~~Export SVG/PDF, export settings en el nodo, import/pegar SVG; export de código~~ (hecho el
   2026-12-07, falta prueba a mano).
6. ~~Edición de vectores: varios puntos, pluma que continúa paths abiertos~~ (hecho el 2026-12-07,
   falta prueba a mano).
Fuera del 100 % de uso diario: prototipado; multiplayer y servidor; versión web.

Deuda conocida:
- Texto: sin listas (Parley tiene una sola sangría por layout; las cajas en línea de Parley 0.14
  exigen un U+FFFC dentro del texto, lo que obligaría a mapear offsets en editor, rangos y hit-testing); el relleno degradado de un rango
  se calcula sobre el box entero de la capa; `text_case` no cambia caracteres cuya mayúscula ocupa
  otro largo en bytes (p. ej. ß); el escaneo de fuentes tarda ~1 s (en segundo plano en la app,
  pero el primer `get_tree` headless lo paga); los documentos con fuentes del sistema se ven con la
  de respaldo en otra máquina (aviso `missing_font`, como Figma). Las capas de texto dentro de
  instancias guardan `text_style_ranges` del componente aunque se sobrescriba `characters` (el
  render los recorta, pero pueden quedar desalineados).
- Estilos y variables: los estilos de pintura no pueden contener variables (en Figma sí); el estilo de
  texto es solo por capa (no por rango); no hay `scopes` ni variables con código de exportación.
- Export SVG: angular y diamante aproximados, `LINEAR_DODGE` = `plus-lighter`, trazos con imagen/angular/
  diamante caen a sólido, `BACKGROUND_BLUR` no se exporta, el PDF rasteriza sombras y desenfoques,
  exportar una página da fondo transparente; el panel solo ofrece escalas (WIDTH/HEIGHT por API) y no
  edita el sufijo. Import SVG: pierde sombras interiores, spread, máscaras SVG, patrones y filtros
  complejos; el texto llega como vectores y el fondo/clip de un frame como VECTOR + máscara.
- Biblioteca y ventanas: la Home, el arrastre de pestañas, su menú, "Link folder…" y las ventanas
  nuevas no se han visto en pantalla (sin inyección de mouse y la captura se niega si el usuario usa
  otra ventana). Las pestañas no se pueden arrastrar de una ventana a otra (GPUI no cruza ventanas
  con drag; usar "Move to new window"). En Wayland la posición de las ventanas nuevas la decide el
  compositor (el desplazamiento en cascada solo vale en X11).
- Archivo: diálogos sin probar a mano (no se pueden automatizar); dos instancias sin archivo
  comparten `untitled.fgm` de recuperación; los ajustes de export no se guardan en el documento.
- Panel de capas, menú contextual, alinear y radios: sin probar a mano (las capturas se bloquean
  cuando el usuario está usando otra ventana: `capture.sh` ahora se niega en ese caso). El
  arrastre en el panel no hace autoscroll en listas largas.
- `sync_instances` recorre todo el documento buscando instancias; falta un índice.
- Índice espacial para el culling de tiles.
- Las rotaciones de padres no se consideran al mover o crear dentro de frames rotados.
- `tools/list` del MCP pesa ~44 KB (bajó de 55 KB con `schema.rs` y descripciones más cortas). Lo que
  más pesa sigue siendo `create_nodes` (~14,5 KB: propiedades, `Paint`, efectos).
- Efectos: `BACKGROUND_BLUR` se guarda pero no se dibuja (Vello CPU no da acceso al fondo);
  faltan `showShadowBehindNode`, blend mode por efecto y por pintura, y `LINEAR_BURN` se
  aproxima con MULTIPLY. Los filtros de Vello CPU no admiten multihilo: el renderer cae a un
  contexto de un hilo cuando el subárbol tiene efectos.
- Gradientes: handles en el canvas sin probar a mano; los angulares no muestran stops en el canvas,
  el lineal no tiene handle de ancho (se pierde el sesgo), solo se entra por el botón del panel.
- Booleanas: el box se ajusta al resultado (`refit_groups` con `boolean_path`), así que los hijos
  pueden salirse del box (como Figma); el texto dentro de una booleana se ignora (faltan contornos de glifos); seleccionar en el canvas
  elige la booleana o sus hijos por box.
- Máscaras: solo de contorno (Figma por defecto usa alfa); una máscara directamente en la página
  no recorta (usar un grupo); la máscara de un grupo/texto
  usa su box.
- Pluma: sin probar a mano todavía (no hay inyección de mouse); al continuar un path solo se ve la
  vista previa de la pluma (no el resto del vector); sin indicación de extremos continuables; no se
  puede arrastrar el tirador en el mismo clic que continúa.
- Vectores: se re-parsean los paths en cada render (cachear si pesa); con varios paths se usa
  la regla de relleno del primero; `spread` de sombras no aplica a vectores; no hay redes
  vectoriales (vertices/segments).
- Edición de puntos: sin probar a mano (solo tests y captura del dibujo); doble clic sobre un
  segmento inserta un punto y luego alterna su tipo; la marquesina elige solo anclas; doblar un
  segmento no conserva la simetría de los puntos suaves vecinos; un rectángulo con radio se aplana
  en curvas.
- Imágenes: recorte (CROP) en el canvas sin probar a mano (solo se ve el contorno de la imagen
  completa); la primera decodificación de una
  imagen grande puede bloquear el hilo de UI si le toca un tile síncrono (precalentar en
  segundo plano); copiar y pegar entre documentos no lleva las imágenes; `fg exec add_image`
  suelto no persiste (las imágenes sin usar no se guardan): usar `create_image` o `batch`.
