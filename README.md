# indicatorAgent

Agente de IA en Rust que convierte una especificación en lenguaje natural en
un indicador TypeScript, valida sus entradas y parámetros con Zod, lo comprueba
con pruebas de propiedades de `fast-check` y solo guarda los archivos si todas
las pruebas pasan.

## Requisitos

- Rust 1.95 or later (edition 2024)
- Node.js 22.14 o posterior y npm
- Credencial del proveedor de chat elegido: OpenCode (`OPENCODE_API_KEY`) u
  OpenRouter (`OPENROUTER_API_KEY`). OpenCode también es necesario para Qwen
  embeddings.

## Configuración

```sh
export OPENCODE_API_KEY="..."
export INDICATOR_AGENT_PROVIDER="opencode" # opencode u openrouter
export INDICATOR_AGENT_MODEL="deepseek-v4.1-flash"
# Opcionales: endpoint genérico o específico para cada proveedor:
# export INDICATOR_AGENT_ENDPOINT="https://opencode.ai/inference/openai/v1/chat/completions"
# export INDICATOR_AGENT_OPENROUTER_ENDPOINT="https://openrouter.ai/api/v1/chat/completions"
# export INDICATOR_AGENT_OPENROUTER_MODEL="deepseek/deepseek-v4.1-flash-1214"
# Para usar OpenRouter, configura también OPENROUTER_API_KEY y
# INDICATOR_AGENT_PROVIDER=openrouter.
# export INDICATOR_AGENT_OPENROUTER_MAX_OUTPUT_TOKENS=4096
export INDICATOR_AGENT_OUTPUT_DIR="sessions/indicator"
# Embeddings opcionales; los valores predeterminados son los de /example:
export INDICATOR_AGENT_EMBEDDING_ENDPOINT="https://opencode.ai/inference/openai/v1/embeddings"
export INDICATOR_AGENT_EMBEDDING_MODEL="qwen3-embedding-8b"
export INDICATOR_AGENT_EMBEDDING_REVISION="opencode-current"
export INDICATOR_AGENT_EMBEDDING_DIMENSIONS=4096
# LanceDB local:
export INDICATOR_AGENT_KNOWLEDGE_DB="data/knowledge.lancedb"
export INDICATOR_AGENT_IMPLEMENTATION_MEMORY_DB="data/implementation_memory.lancedb"
# Solo para depuración; false por defecto:
export INDICATOR_AGENT_DEBUG_SAVE_SPEC=false
```

`src/connectors/` proporciona la API interna normalizada de chat y embeddings.
El agente elige OpenCode por defecto (DeepSeek V4.1 Flash) u OpenRouter mediante
`INDICATOR_AGENT_PROVIDER`; `INDICATOR_AGENT_MODEL` cambia el modelo elegido
(por ejemplo, `deepseek-v4.1-flash` o `gpt-6-luna` en OpenCode). OpenRouter usa
por defecto `deepseek/deepseek-v4.1-flash-1214`, como en `/example/`.
`INDICATOR_AGENT_ENDPOINT` permite reemplazar el endpoint del proveedor activo;
también existen `INDICATOR_AGENT_OPENCODE_ENDPOINT` y
`INDICATOR_AGENT_OPENROUTER_ENDPOINT` para configurar cada adaptador por
separado. Todas las etapas del agente master y sus subagentes usan la misma API
de chat. Los embeddings se envían a OpenCode con Qwen
(`qwen3-embedding-8b`) a través de la API de conectores, independientemente del
proveedor de chat. Las solicitudes incluyen el prompt del usuario y las etapas
necesarias para generar y reparar el indicador.
`memory_admin` recorre `src/memory/precharged` al iniciar, calcula SHA-256 por
archivo TypeScript e indexa en la tabla `knowledge` de LanceDB los archivos
nuevos o modificados. Los vectores usan `qwen3-embedding-8b` de OpenCode, 4096
dimensiones y la revisión `opencode-current`, igual que `/example`. Los archivos
sin cambios no se vuelven a enviar para embeddings; cambios de modelo, revisión
o formato de fragmentos fuerzan la reindexación correspondiente. Los archivos
eliminados se retiran del índice después de una sincronización correcta.
Se admiten los overrides `INDICATOR_AGENT_EMBEDDING_REVISION`,
`INDICATOR_AGENT_EMBEDDING_DIMENSIONS` y
`INDICATOR_AGENT_EMBEDDING_TIMEOUT_SECONDS`; los valores predeterminados son los
indicados arriba y 30 segundos, respectivamente.

La base LanceDB local está en `data/knowledge.lancedb` por defecto; se puede
cambiar con `INDICATOR_AGENT_KNOWLEDGE_DB`. Tras expandir la especificación,
`memory_admin` busca fragmentos similares y los pasa a `specBuilder` como
referencias no confiables. El código curado se envía al endpoint de embeddings
en la primera indexación y cuando cambia; cada búsqueda envía también la
especificación del indicador. Si la indexación o búsqueda falla, el agente
continúa sin ese contexto. `data/knowledge.lancedb/` está excluido de Git.

La memoria de implementaciones exitosas es independiente: usa la base
`data/implementation_memory.lancedb`, configurable con
`INDICATOR_AGENT_IMPLEMENTATION_MEMORY_DB`. No comparte base, tablas ni registros
con `knowledge`. Después de la expansión de la especificación, `memory_admin`
busca casos anteriores por embedding y contrato. Si el contrato coincide,
recupera la especificación, el TypeScript y los tests guardados; `specBuilder`
vuelve a compilar y ejecutar las pruebas antes de reutilizarlos. Si solo hay un
caso parecido, se entrega como referencia no confiable y se genera/valida código
para la petición actual. Solo se guarda una nueva experiencia después de superar
las pruebas y guardar los artefactos. Cada registro contiene la especificación,
el TypeScript, los tests, hashes y metadatos de validación; no conserva el prompt
original ni sesiones completas. El JavaScript se vuelve a compilar. Un fallo de
esta memoria no impide generar el indicador ni afecta a `knowledge`.

Las preferencias visuales explícitas se aplican aparte del contrato de cálculo:
por ejemplo, “color verde” conserva el TypeScript del RSI compatible y cambia el
color de la vista previa. `data/implementation_memory.lancedb/` también está
excluido de Git.
Con `INDICATOR_AGENT_DEBUG_SAVE_SPEC=true`, `master` guarda la especificación
ampliada como `spec.json` en la carpeta del indicador inmediatamente después de
generarla. El valor predeterminado es `false`; activarlo no cambia la validación
ni el guardado del código y los tests. Si ya hay archivos para ese indicador,
la especificación y los artefactos generados se reemplazan al guardar una nueva
versión.

El agente informa su progreso por `stderr`: etapas y decisiones de los
subagentes, tamaños de respuestas, tiempos, validaciones, comandos ejecutados y
diagnósticos acotados cuando falla una prueba. No imprime la clave de API ni el
contenido completo de los prompts o respuestas del modelo.

Cada ejecución recibe un `session_id`. Al terminar, guarda todos sus eventos en
`sessions/<session_id>/session.json` y una copia de `src/report/report.html` como
`sessions/<session_id>/timeline.html`, tanto si finaliza con éxito como si es
rechazada o falla. El archivo de sesión incluye el prompt, los outputs generados
por cada etapa y los diagnósticos completos; no incluye la clave de API. También
registra el recorrido de `memory_admin`: escaneo, archivos
actualizados/sin cambios/eliminados, lotes y resultado de embeddings, y búsqueda
con duración, cantidad y rutas de los fragmentos. No guarda el contenido fuente
ni los vectores en esos eventos. El directorio y sus archivos se crean con
permisos privados en sistemas Unix, y `sessions/` está excluido de Git. Los
eventos se mantienen en memoria y se persisten al final del flujo.

Todos los eventos comparten un sobre con `sequence`, `timestamp_unix_ms`,
`stage` y `event`; los demás campos son atributos JSON abiertos. Para registrar
atributos nuevos se puede usar `SessionLogger::record_with_fields` sin cambiar
el esquema del logger ni el reporte. El timeline muestra esos atributos en el
detalle y no asigna significado especial a nombres concretos de etapas o
eventos. Los eventos con `elapsed_ms`/`duration_ms` se muestran como tramos; si
se necesita emparejar inicio y fin, se pueden enviar `span_id` y `phase` con
los valores `start` y `end`.

No se muestra una interfaz durante la ejecución. Al finalizar, abre
`sessions/<session_id>/timeline.html` en el navegador para consultar el timeline
generado con una copia embebida de los datos de `session.json`, sin servidor ni
selector de archivos.

## UI chat

Install the UI dependencies, then run the agent API and web interface in
separate terminals from the repository root:

```sh
npm --prefix ui install
```

Terminal 1:

```sh
cargo run -- serve
```

Terminal 2:

```sh
npm --prefix ui run dev
```

Open `http://127.0.0.1:5173`. Chat requests run through the agent API on port
`3001`; after validation, the API returns the session preview URL at
`/sessions/<session_id>/indicator`, and the conversation displays that preview in
an iframe. For chat requests, the agent writes the generated indicator artifacts
directly to `sessions/<session_id>/indicator` (without installed dependencies).
The API serves only preview assets from each session directory; session logs
remain private. The UI proxies session previews and chart assets to the API.

## Uso

```sh
cargo run -- "Crea un RSI con periodo configurable de 14, usando los cierres."
```

También se puede escribir el prompt por entrada estándar:

```sh
cargo run
```

El `master` coordina los subagentes `Interpreter`, `specIndicator`,
`memory_admin` y `specBuilder`, cada uno en su propio directorio bajo
`src/subagents/`.
`Interpreter` rechaza peticiones que no solicitan un indicador o que no
contienen una especificación mínima. `specIndicator` convierte la petición en
un contrato estructurado que usa una o más series `O`, `H`, `L`, `C`, `V` o
`T`, define la salida e incluye los esquemas Zod, los tipos TypeScript inferidos
y exactamente tres propiedades `fc.property(...)` con su código explícito.
`specBuilder` copia esas propiedades en el test, añade comprobaciones
deterministas, compila con TypeScript en modo estricto y ejecuta los tests en un
entorno temporal aislado. Si una propiedad falla, repara su código con el
diagnóstico y vuelve a ejecutarlo sin cambiar su descripción/invariante; si
persiste el fallo, continúa con la reparación de la implementación.
Además, cada indicador debe pasar una prueba con 5.000 barras OHLCV
deterministas. Puede reparar la especificación/código hasta cinco intentos.

Indicators must export `calculate(input)` and return a series of numbers or
`null` (for example, during the warm-up period). Validated files are saved under
`sessions/indicator/` by default (or in the directory configured by
`INDICATOR_AGENT_OUTPUT_DIR`). Each indicator is stored in its own folder with
the TypeScript source, compiled JavaScript, tests, a `package.json`, and a
preview `index.html`. After `specBuilder`, `visualBuilder` creates the page and
configures a scalar-series visualization with `open-charts`, using aligned
synthetic OHLCV data and an independent panel/scale for indicators with
different ranges. The current `specBuilder` output is `(number | null)[]`.

For chat requests, `visualBuilder` also writes a versioned
`visualization.json` contract containing the validated indicator metadata,
module name, visual style, and `open-charts` panel/sample instructions. The chat
API returns this contract to `/ui`, which calculates the generated indicator
module and renders it with `open-charts` directly in the conversation. The
existing generated HTML preview remains available as a separate link and as a
fallback for older saved chats.

To view the generated page, install the `open-charts` dependencies once and
start its local server:

```sh
npm --prefix sessions/indicator/<slug> install --ignore-scripts
npm --prefix open-charts install
npm --prefix open-charts run preview:generated
# Open http://127.0.0.1:5174/generated_indicators/<slug>/index.html
```

Para volver a ejecutar los tests desde la carpeta del indicador:

```sh
npm install --ignore-scripts
npm test
```

