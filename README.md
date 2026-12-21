# indicatorAgent

Agente de IA en Rust que convierte una especificación en lenguaje natural en
un indicador TypeScript, valida sus entradas y parámetros con Zod, lo comprueba
con pruebas de propiedades de `fast-check` y solo guarda los archivos si todas
las pruebas pasan.

## Requisitos

- Rust (edition 2024)
- Node.js 22.14 o posterior y npm
- Credencial de OpenCode (`OPENCODE_API_KEY`)

## Configuración

```sh
export OPENCODE_API_KEY="..."
# Opcionales:
export INDICATOR_AGENT_ENDPOINT="https://opencode.ai/inference/openai/v1/chat/completions"
export INDICATOR_AGENT_MODEL="deepseek-v4.1-flash"
export INDICATOR_AGENT_OUTPUT_DIR="generated_indicators"
# Solo para depuración; false por defecto:
export INDICATOR_AGENT_DEBUG_SAVE_SPEC=false
```

El agente usa OpenCode con DeepSeek V4.1 Flash por defecto, mediante el endpoint
OpenAI-compatible usado en `example/`. `INDICATOR_AGENT_ENDPOINT` y
`INDICATOR_AGENT_MODEL` permiten cambiar endpoint y modelo. Las solicitudes
incluyen el prompt del usuario y las etapas necesarias para generar y reparar
el indicador.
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
un único archivo `sessions/<session_id>/session.json`, tanto si finaliza con
éxito como si es rechazada o falla. El archivo incluye el prompt, los outputs
generados por cada etapa y los diagnósticos completos; no incluye la clave de
API. El directorio y el archivo se crean con permisos privados en sistemas Unix,
y `sessions/` está excluido de Git. Los eventos se mantienen en memoria y se
persisten al final del flujo.

## Uso

```sh
cargo run -- "Crea un RSI con periodo configurable de 14, usando los cierres."
```

También se puede escribir el prompt por entrada estándar:

```sh
cargo run
```

El `master` coordina los subagentes `Interpreter`, `specIndicator` y
`specBuilder`, cada uno en su propio directorio bajo `src/subagents/`.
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

Los indicadores deben exportar `calculate(input)` y devolver una serie de
números o `null` (por ejemplo, para el periodo de calentamiento). Los archivos
aprobados se guardan en `generated_indicators/` (o en el directorio indicado
por `INDICATOR_AGENT_OUTPUT_DIR`), cada indicador en su propia carpeta con el
el código TypeScript y su compilación JavaScript, los tests, un `package.json` y
un `index.html` de vista previa. Después
de `specBuilder`, `visualBuilder` genera la página y configura una visualización
de serie escalar con `open-charts`; usa datos OHLCV sintéticos alineados y un
panel/escala independiente para no deformar indicadores con rangos distintos.
La salida actual de `specBuilder` es `(number | null)[]`.

Para ver la página generada, instala las dependencias de `open-charts` una vez y
arranca su servidor local:

```sh
npm --prefix generated_indicators/<slug> install --ignore-scripts
npm --prefix open-charts install
npm --prefix open-charts run preview:generated
# Abre http://127.0.0.1:5174/generated_indicators/<slug>/index.html
```

Para volver a ejecutar los tests desde la carpeta del indicador:

```sh
npm install --ignore-scripts
npm test
```

