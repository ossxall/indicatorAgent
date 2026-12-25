import * as ts from "typescript";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { ChartGenerator, type ChartDocument, type OHLCV } from "open-charts";
import { createOHLCV } from "../utils.js";
import {
  buildIndicatorVisualDocument,
  validateIndicatorOutput,
} from "./indicator-visual.js";
import type {
  CompileResponse,
  SourceValidationResponse,
} from "./types.js";

const OHLCV_BAR_COUNT = 1_000;
const MAX_SOURCE_LENGTH = 200_000;
const COMPILER_DIRECTORY = dirname(fileURLToPath(import.meta.url));
const ZOD_MODULE_URL = import.meta.resolve("zod");
const OPEN_CHARTS_MODULE_URL = import.meta.resolve("open-charts");
const MILLISECONDS_PER_SECOND = 1_000;
const SERIES_TYPES = new Set([
  "candles",
  "bars",
  "line",
  "step",
  "dots",
  "area",
  "histogram",
  "band",
  "profile",
  "priceLine",
  "timeLine",
  "custom",
]);

interface ContractContext {
  readonly ChartGenerator: typeof ChartGenerator;
  readonly ohlcvData: readonly OHLCV[];
}

interface RuntimeSchema {
  parse(value: unknown): unknown;
}

type ContractModule = {
  IndicatorInputSchema?: RuntimeSchema;
  IndicatorOptionsSchema?: RuntimeSchema;
  calculate?: (
    input: unknown,
    options?: unknown,
  ) => unknown;
  buildVisuals?: (
    input: unknown,
    output: unknown,
    options?: unknown,
  ) => unknown;
  run?: (context: ContractContext) => unknown | Promise<unknown>;
};

type ContractMode = "indicator-visual" | "run";

export interface CompileOptions {
  log?: (message: string) => void;
}

export async function compileContract(
  source: string,
  options: CompileOptions = {},
): Promise<CompileResponse> {
  log(options, `Starting compilation (${typeof source === "string" ? source.length : 0} source characters).`);

  if (typeof source !== "string" || source.trim().length === 0) {
    return failure("Contract source must not be empty.", options);
  }
  if (source.length > MAX_SOURCE_LENGTH) {
    return failure(
      `Contract source exceeds ${MAX_SOURCE_LENGTH} characters.`,
      options,
    );
  }

  try {
    log(options, "Parsing the contract and checking its imports.");
    const sourceFile = ts.createSourceFile(
      "contract.ts",
      source,
      ts.ScriptTarget.Latest,
      true,
      ts.ScriptKind.TS,
    );

    const importError = validateModuleDependencies(sourceFile);
    if (importError !== undefined) {
      return failure(
        importError,
        options,
      );
    }

    if (containsDynamicImport(sourceFile)) {
      return failure(
        "Dynamic imports are not allowed in a contract. Use the values provided to run(context).",
        options,
      );
    }

    const contractModeResult = detectContractMode(sourceFile);
    if (!contractModeResult.ok) {
      return failure(contractModeResult.error, options);
    }

    log(options, "Transpiling TypeScript to JavaScript.");
    const runtimeSource = rewriteAllowedModuleSpecifiers(source, sourceFile);
    const transpiled = ts.transpileModule(runtimeSource, {
      fileName: "contract.ts",
      reportDiagnostics: true,
      compilerOptions: {
        target: ts.ScriptTarget.ES2022,
        module: ts.ModuleKind.ESNext,
        strict: true,
      },
    });
    const syntaxErrors = (transpiled.diagnostics ?? [])
      .filter((diagnostic) => diagnostic.category === ts.DiagnosticCategory.Error)
      .map(formatDiagnostic);

    if (syntaxErrors.length > 0) {
      log(options, `Transpilation failed with ${syntaxErrors.length} error(s).`);
      return { ok: false, errors: syntaxErrors };
    }
    log(
      options,
      contractModeResult.mode === "indicator-visual"
        ? "Type-checking the indicator and visual contracts."
        : "Type-checking the run(context) contract.",
    );
    const typeErrors = typeCheckContract(
      source,
      sourceFile,
      contractModeResult.mode,
    );
    if (typeErrors.length > 0) {
      log(options, `Type-checking failed with ${typeErrors.length} error(s).`);
      return { ok: false, errors: typeErrors };
    }
    log(
      options,
      `Transpilation completed (${Buffer.byteLength(transpiled.outputText)} output bytes).`,
    );

    const moduleUrl = `data:text/javascript;base64,${Buffer.from(
      transpiled.outputText,
      "utf8",
    ).toString("base64")}`;
    log(options, "Loading the contract module.");
    const contract = (await import(moduleUrl)) as ContractModule;

    log(options, `Preparing ${OHLCV_BAR_COUNT} OHLCV bars.`);
    const ohlcvData = Object.freeze(
      createOHLCV(OHLCV_BAR_COUNT).map((bar) => Object.freeze(bar)),
    );
    let result: unknown;
    if (contractModeResult.mode === "indicator-visual") {
      const inputSchema = requireRuntimeSchema(
        contract.IndicatorInputSchema,
        "IndicatorInputSchema",
      );
      const optionsSchema = requireRuntimeSchema(
        contract.IndicatorOptionsSchema,
        "IndicatorOptionsSchema",
      );
      if (
        typeof contract.calculate !== "function" ||
        typeof contract.buildVisuals !== "function"
      ) {
        return failure(
          "Indicator and visual contracts must export calculate and buildVisuals functions.",
          options,
        );
      }

      const parsedInput = inputSchema.parse(createIndicatorInput(ohlcvData));
      validateIndicatorInput(parsedInput, ohlcvData);
      freezeInputSeries(parsedInput);
      const parsedOptions = optionsSchema.parse({});
      if (!isRecord(parsedOptions)) {
        throw new TypeError("IndicatorOptionsSchema must parse to an options object.");
      }
      Object.freeze(parsedOptions);

      log(options, "Executing calculate(input, options).");
      const output = contract.calculate(parsedInput, parsedOptions);
      validateIndicatorOutput(output, ohlcvData.length);
      log(options, "Executing buildVisuals(input, output, options).");
      const visuals = contract.buildVisuals(
        parsedInput,
        output,
        parsedOptions,
      );
      log(options, "Validating indicator output and adapting visuals.");
      result = buildIndicatorVisualDocument(ohlcvData, output, visuals);
    } else {
      if (typeof contract.run !== "function") {
        return failure("Contract must export a run(context) function.", options);
      }
      log(options, "Executing run(context).");
      result = await contract.run(
        Object.freeze({ ChartGenerator, ohlcvData }),
      );
    }
    log(options, "Contract execution completed. Validating the chart document.");

    const document = validateChartDocument(result);
    validateChartTimelines(document);
    const seriesCount = document.charts.reduce(
      (total, chart) => total + chart.series.length,
      0,
    );
    log(
      options,
      `Validation succeeded (${document.charts.length} chart(s), ${seriesCount} series).`,
    );

    return {
      ok: true,
      document,
    };
  } catch (error) {
    return failure(errorMessage(error), options);
  }
}

function createIndicatorInput(ohlcvData: readonly OHLCV[]): Record<string, number[]> {
  return {
    O: ohlcvData.map((bar) => bar.open),
    H: ohlcvData.map((bar) => bar.high),
    L: ohlcvData.map((bar) => bar.low),
    C: ohlcvData.map((bar) => bar.close),
    V: ohlcvData.map((bar) => bar.volume),
    T: ohlcvData.map((bar) => bar.time * MILLISECONDS_PER_SECOND),
  };
}

function validateIndicatorInput(
  value: unknown,
  ohlcvData: readonly OHLCV[],
): void {
  if (!isRecord(value)) {
    throw new TypeError("IndicatorInputSchema must parse to an input object.");
  }
  for (const name of ["O", "H", "L", "C", "V", "T"] as const) {
    const series = value[name];
    if (!Array.isArray(series) || series.length !== ohlcvData.length) {
      throw new TypeError(
        `Indicator input series '${name}' must have length ${ohlcvData.length}.`,
      );
    }
    for (const [index, item] of series.entries()) {
      if (
        !isFiniteNumber(item) ||
        (name === "T" &&
          (!Number.isInteger(item) ||
            item !== ohlcvData[index]!.time * MILLISECONDS_PER_SECOND))
      ) {
        throw new TypeError(
          `Indicator input series '${name}' has an invalid or misaligned value at index ${index}.`,
        );
      }
    }
  }

  const times = value.T as number[];
  for (let index = 1; index < times.length; index += 1) {
    if (times[index]! <= times[index - 1]!) {
      throw new TypeError("Indicator input T must be strictly increasing.");
    }
  }
}

function freezeInputSeries(value: unknown): void {
  if (!isRecord(value)) return;
  for (const series of Object.values(value)) {
    if (Array.isArray(series)) Object.freeze(series);
  }
  Object.freeze(value);
}

function requireRuntimeSchema(
  value: RuntimeSchema | undefined,
  name: string,
): RuntimeSchema {
  if (!isRecord(value) || typeof value.parse !== "function") {
    throw new TypeError(`${name} must export a schema with a parse method.`);
  }
  return value as unknown as RuntimeSchema;
}

export function validateCalculationModule(source: string): SourceValidationResponse {
  if (typeof source !== "string" || source.trim().length === 0) {
    return { ok: false, errors: ["Calculation source must not be empty."] };
  }
  if (source.length > MAX_SOURCE_LENGTH) {
    return {
      ok: false,
      errors: [`Calculation source exceeds ${MAX_SOURCE_LENGTH} characters.`],
    };
  }

  const sourceFile = ts.createSourceFile(
    "calculation.ts",
    source,
    ts.ScriptTarget.Latest,
    true,
    ts.ScriptKind.TS,
  );

  const imports = sourceFile.statements.filter(
    (statement) =>
      ts.isImportDeclaration(statement) ||
      ts.isImportEqualsDeclaration(statement),
  );
  if (
    imports.some(
      (statement) =>
        !ts.isImportDeclaration(statement) || !isZodImport(statement),
    )
  ) {
    return {
      ok: false,
      errors: [
        "Only `import { z } from \"zod\"` is allowed in a calculation module.",
      ],
    };
  }
  if (containsDynamicImport(sourceFile)) {
    return {
      ok: false,
      errors: ["Dynamic imports are not allowed in a calculation module."],
    };
  }

  const exportsCalculate = sourceFile.statements.some(
    (statement) =>
      ts.isFunctionDeclaration(statement) &&
      statement.name?.text === "calculate" &&
      statement.modifiers?.some(
        (modifier) => modifier.kind === ts.SyntaxKind.ExportKeyword,
      ),
  );
  if (!exportsCalculate) {
    return {
      ok: false,
      errors: ["Calculation module must export a calculate function."],
    };
  }

  const transpiled = ts.transpileModule(source, {
    fileName: "calculation.ts",
    reportDiagnostics: true,
    compilerOptions: {
      target: ts.ScriptTarget.ES2022,
      module: ts.ModuleKind.ESNext,
      strict: true,
    },
  });
  const transpileErrors = (transpiled.diagnostics ?? [])
    .filter((diagnostic) => diagnostic.category === ts.DiagnosticCategory.Error)
    .map(formatDiagnostic);
  if (transpileErrors.length > 0) {
    return { ok: false, errors: transpileErrors };
  }

  const typeErrors = typeCheckCalculation(source);
  return typeErrors.length > 0
    ? { ok: false, errors: typeErrors }
    : { ok: true };
}

function validateChartDocument(value: unknown): ChartDocument {
  const serialized = JSON.stringify(value);
  if (serialized === undefined) {
    throw new TypeError("Contract must return a JSON-serializable ChartDocument.");
  }

  const document: unknown = JSON.parse(serialized);
  if (!isRecord(document) || document.schemaVersion !== 1) {
    throw new TypeError("Contract must return a ChartDocument with schemaVersion 1.");
  }
  if (!Array.isArray(document.charts)) {
    throw new TypeError("ChartDocument.charts must be an array.");
  }
  if (document.charts.length === 0) {
    throw new TypeError("ChartDocument must contain at least one chart.");
  }

  const chartIds = new Set<string>();
  for (const chart of document.charts) {
    if (
      !isRecord(chart) ||
      typeof chart.id !== "string" ||
      chart.id.trim().length === 0 ||
      typeof chart.title !== "string" ||
      chart.title.trim().length === 0 ||
      !Array.isArray(chart.series)
    ) {
      throw new TypeError("Each chart must have an id, title, and series array.");
    }
    if (chart.series.length === 0) {
      throw new TypeError(`Chart '${chart.id}' must contain at least one series.`);
    }
    if (chartIds.has(chart.id)) {
      throw new TypeError(`Chart IDs must be unique: '${chart.id}'.`);
    }
    chartIds.add(chart.id);

    const seriesIds = new Set<string>();
    for (const series of chart.series) {
      if (
        !isRecord(series) ||
        typeof series.id !== "string" ||
        series.id.trim().length === 0 ||
        typeof series.label !== "string" ||
        series.label.trim().length === 0 ||
        typeof series.color !== "string" ||
        series.color.trim().length === 0 ||
        typeof series.type !== "string" ||
        !SERIES_TYPES.has(series.type) ||
        !Array.isArray(series.data)
      ) {
        throw new TypeError(
          `Chart '${chart.id}' contains an invalid series definition.`,
        );
      }
      if (seriesIds.has(series.id)) {
        throw new TypeError(
          `Series IDs must be unique within chart '${chart.id}': '${series.id}'.`,
        );
      }
      seriesIds.add(series.id);
      validateSeriesData(series, chart.id);
    }
  }

  return document as unknown as ChartDocument;
}

function validateSeriesData(
  series: Record<string, unknown>,
  chartId: string,
): void {
  const data = series.data as unknown[];
  if (series.type === "priceLine" && !isFiniteNumber(series.price)) {
    throw new TypeError(`Price line series '${series.id}' has an invalid price.`);
  }
  if (series.type === "timeLine" && !isFiniteNumber(series.time)) {
    throw new TypeError(`Time line series '${series.id}' has an invalid time.`);
  }
  let previousTime = Number.NEGATIVE_INFINITY;
  for (const [index, point] of data.entries()) {
    if (!isRecord(point) || !isFiniteNumber(point.time)) {
      throw new TypeError(
        `Series '${series.id}' in chart '${chartId}' has an invalid point at index ${index}.`,
      );
    }
    if (point.time <= previousTime) {
      throw new TypeError(
        `Series '${series.id}' in chart '${chartId}' must use a strictly increasing timeline.`,
      );
    }
    previousTime = point.time;

    if (series.type === "candles" || series.type === "bars") {
      const candleFields = ["open", "high", "low", "close", "volume"];
      if (
        candleFields.some((field) => !isFiniteNumber(point[field])) ||
        (point.high as number) < Math.max(point.open as number, point.close as number) ||
        (point.low as number) > Math.min(point.open as number, point.close as number) ||
        (point.volume as number) < 0
      ) {
        throw new TypeError(
          `OHLC series '${series.id}' contains invalid OHLCV data.`,
        );
      }
      continue;
    }

    if (series.type === "profile" || series.type === "priceLine" || series.type === "timeLine") {
      continue;
    }

    if (series.type === "band") {
      if (
        (point.upper !== null && !isFiniteNumber(point.upper)) ||
        (point.lower !== null && !isFiniteNumber(point.lower))
      ) {
        throw new TypeError(
          `Band series '${series.id}' contains a non-finite value.`,
        );
      }
      continue;
    }

    if (point.value !== null && !isFiniteNumber(point.value)) {
      throw new TypeError(
        `Value series '${series.id}' contains a non-finite value.`,
      );
    }
  }
}

function validateChartTimelines(document: ChartDocument): void {
  for (const chart of document.charts) {
    const firstSeries = chart.series[0];
    if (!firstSeries) continue;
    const timeline = firstSeries.data.map((point) => point.time);

    for (const series of chart.series.slice(1)) {
      if (
        series.data.length !== timeline.length ||
        series.data.some((point, index) => point.time !== timeline[index])
      ) {
        throw new TypeError(
          `Series '${series.id}' in chart '${chart.id}' is not aligned with the chart timeline.`,
        );
      }
    }
  }
}

function typeCheckContract(
  source: string,
  sourceFile: ts.SourceFile,
  mode: ContractMode,
): string[] {
  const runFunction = sourceFile.statements.find(
    (statement): statement is ts.FunctionDeclaration =>
      ts.isFunctionDeclaration(statement) &&
      statement.name?.text === "run" &&
      hasModifier(statement, ts.SyntaxKind.ExportKeyword),
  );
  const edits: Array<{ position: number; text: string }> = [];

  if (mode === "run" || runFunction !== undefined) {
    if (!runFunction || runFunction.parameters.length !== 1) {
      return [
        "Legacy contract must export a run(context) function with exactly one context parameter.",
      ];
    }

    const parameter = runFunction.parameters[0];
    if (!parameter?.name) {
      return ["Contract run(context) must declare its context parameter."];
    }
    if (!parameter.type) {
      edits.push({
        position: parameter.name.end,
        text: ": __ContractContext",
      });
    }
  }

  const typedSource = applyEdits(source, edits);
  const runTypeCheck =
    mode === "run" || runFunction !== undefined
      ? `
type __ContractContext = {
  readonly ChartGenerator: typeof import("open-charts").ChartGenerator;
  readonly ohlcvData: readonly import("open-charts").OHLCV[];
};
const __checkedRun: (
  context: __ContractContext,
) => import("open-charts").ChartDocument | Promise<import("open-charts").ChartDocument> = run;
`
      : "";
  const indicatorVisualTypeCheck =
    mode === "indicator-visual"
      ? `
// Preserve the union of a parsed schema object's property types for
// Object.values(); the standard library otherwise widens this to unknown[].
declare global {
  interface ObjectConstructor {
    values<T extends object>(value: T): Array<T[keyof T]>;
  }
}
const __indicatorContractInput = IndicatorInputSchema.parse({
  O: [] as number[],
  H: [] as number[],
  L: [] as number[],
  C: [] as number[],
  V: [] as number[],
  T: [] as number[],
});
const __indicatorContractOptions = IndicatorOptionsSchema.parse({});
const __checkedCalculate: (
  input: typeof __indicatorContractInput,
  options?: typeof __indicatorContractOptions,
) => ReturnType<typeof calculate> = calculate;
const __indicatorContractOutput = __checkedCalculate(
  __indicatorContractInput,
  __indicatorContractOptions,
);
const __checkedBuildVisuals: (
  input: typeof __indicatorContractInput,
  output: typeof __indicatorContractOutput,
  options?: typeof __indicatorContractOptions,
) => unknown = buildVisuals;
__checkedBuildVisuals(
  __indicatorContractInput,
  __indicatorContractOutput,
  __indicatorContractOptions,
);
`
      : "";
  const checkSource = `${typedSource}
${runTypeCheck}
${indicatorVisualTypeCheck}
`;
  return typeCheckSource(
    checkSource,
    resolve(COMPILER_DIRECTORY, "__contract_check__.ts"),
    mode === "indicator-visual",
  );
}

function typeCheckSource(
  checkSource: string,
  checkFileName: string,
  ignoreGeneratedCyclicInferenceDiagnostics = false,
): string[] {
  const compilerOptions: ts.CompilerOptions = {
    target: ts.ScriptTarget.ES2022,
    module: ts.ModuleKind.NodeNext,
    moduleResolution: ts.ModuleResolutionKind.NodeNext,
    strict: true,
    noEmit: true,
    skipLibCheck: true,
  };
  const host = ts.createCompilerHost(compilerOptions);
  const originalGetSourceFile = host.getSourceFile.bind(host);
  const originalFileExists = host.fileExists.bind(host);
  const originalReadFile = host.readFile.bind(host);
  host.getSourceFile = (
    fileName,
    languageVersion,
    onError,
    shouldCreateNewSourceFile,
  ) =>
    resolve(fileName) === checkFileName
      ? ts.createSourceFile(
          fileName,
          checkSource,
          languageVersion,
          true,
          ts.ScriptKind.TS,
        )
      : originalGetSourceFile(
          fileName,
          languageVersion,
          onError,
          shouldCreateNewSourceFile,
        );
  host.fileExists = (fileName) =>
    resolve(fileName) === checkFileName || originalFileExists(fileName);
  host.readFile = (fileName) =>
    resolve(fileName) === checkFileName ? checkSource : originalReadFile(fileName);

  const program = ts.createProgram([checkFileName], compilerOptions, host);
  return ts
    .getPreEmitDiagnostics(program)
    .filter(
      (diagnostic) =>
        !(
          ignoreGeneratedCyclicInferenceDiagnostics &&
          diagnostic.code === 7022
        ),
    )
    .map(formatDiagnostic);
}

interface ContractModeSuccess {
  readonly ok: true;
  readonly mode: ContractMode;
}

interface ContractModeFailure {
  readonly ok: false;
  readonly error: string;
}

function detectContractMode(
  sourceFile: ts.SourceFile,
): ContractModeSuccess | ContractModeFailure {
  const exportedNames = collectExportedNames(sourceFile);
  const indicatorVisualExports = [
    "IndicatorInputSchema",
    "IndicatorOptionsSchema",
    "calculate",
    "buildVisuals",
  ] as const;
  const hasAnyIndicatorVisualExport = indicatorVisualExports.some((name) =>
    exportedNames.has(name),
  );

  if (hasAnyIndicatorVisualExport) {
    const missingExports = indicatorVisualExports.filter(
      (name) => !exportedNames.has(name),
    );
    if (missingExports.length > 0) {
      return {
        ok: false,
        error: `Indicator + visual contract is incomplete. Missing exports: ${missingExports.join(", ")}.`,
      };
    }
    return { ok: true, mode: "indicator-visual" };
  }

  if (exportedNames.has("run")) {
    return { ok: true, mode: "run" };
  }
  return {
    ok: false,
    error:
      "Contract must export a run(context) function or the complete indicator + visual exports: IndicatorInputSchema, IndicatorOptionsSchema, calculate, and buildVisuals.",
  };
}

function collectExportedNames(sourceFile: ts.SourceFile): Set<string> {
  const names = new Set<string>();
  for (const statement of sourceFile.statements) {
    if (
      ts.isFunctionDeclaration(statement) ||
      ts.isClassDeclaration(statement) ||
      ts.isInterfaceDeclaration(statement) ||
      ts.isTypeAliasDeclaration(statement)
    ) {
      if (hasModifier(statement, ts.SyntaxKind.ExportKeyword)) {
        if (statement.name) names.add(statement.name.text);
      }
      continue;
    }

    if (ts.isVariableStatement(statement)) {
      if (!hasModifier(statement, ts.SyntaxKind.ExportKeyword)) continue;
      for (const declaration of statement.declarationList.declarations) {
        if (ts.isIdentifier(declaration.name)) names.add(declaration.name.text);
      }
      continue;
    }

    if (
      ts.isExportDeclaration(statement) &&
      statement.moduleSpecifier === undefined &&
      statement.exportClause &&
      ts.isNamedExports(statement.exportClause)
    ) {
      for (const element of statement.exportClause.elements) {
        names.add(element.name.text);
      }
    }
  }
  return names;
}

function hasModifier(
  node: ts.Node & { modifiers?: ts.NodeArray<ts.ModifierLike> },
  kind: ts.SyntaxKind,
): boolean {
  return node.modifiers?.some((modifier) => modifier.kind === kind) ?? false;
}

function typeCheckCalculation(source: string): string[] {
  return typeCheckSource(
    source,
    resolve(COMPILER_DIRECTORY, "__calculation_check__.ts"),
  );
}

function applyEdits(
  source: string,
  edits: readonly { position: number; text: string }[],
): string {
  return [...edits]
    .sort((left, right) => right.position - left.position)
    .reduce(
      (result, edit) =>
        `${result.slice(0, edit.position)}${edit.text}${result.slice(edit.position)}`,
      source,
    );
}

function containsDynamicImport(sourceFile: ts.SourceFile): boolean {
  let found = false;
  const visit = (node: ts.Node): void => {
    if (
      ts.isCallExpression(node) &&
      node.expression.kind === ts.SyntaxKind.ImportKeyword
    ) {
      found = true;
      return;
    }
    if (!found) ts.forEachChild(node, visit);
  };
  visit(sourceFile);
  return found;
}

function validateModuleDependencies(
  sourceFile: ts.SourceFile,
): string | undefined {
  for (const statement of sourceFile.statements) {
    if (ts.isImportEqualsDeclaration(statement)) {
      return "Import-equals declarations are not allowed in a contract.";
    }
    if (ts.isImportDeclaration(statement)) {
      const moduleName = getModuleName(statement.moduleSpecifier);
      if (moduleName === "zod" && isZodImport(statement)) continue;
      if (moduleName === "open-charts") continue;
      return (
        "Only `import { z } from \"zod\"` and imports or re-exports from " +
        "\"open-charts\" are allowed in a contract."
      );
    }
    if (
      ts.isExportDeclaration(statement) &&
      statement.moduleSpecifier !== undefined &&
      getModuleName(statement.moduleSpecifier) !== "open-charts"
    ) {
      return "Contract re-exports are only allowed from \"open-charts\".";
    }
  }
  return undefined;
}

function getModuleName(moduleSpecifier: ts.Expression): string | undefined {
  return ts.isStringLiteral(moduleSpecifier) ? moduleSpecifier.text : undefined;
}

function isZodImport(statement: ts.ImportDeclaration): boolean {
  const clause = statement.importClause;
  if (
    getModuleName(statement.moduleSpecifier) !== "zod" ||
    !clause ||
    clause.isTypeOnly ||
    clause.name ||
    !clause.namedBindings ||
    !ts.isNamedImports(clause.namedBindings) ||
    clause.namedBindings.elements.length !== 1
  ) {
    return false;
  }

  const [specifier] = clause.namedBindings.elements;
  return Boolean(
    specifier &&
      !specifier.isTypeOnly &&
      !specifier.propertyName &&
      specifier.name.text === "z",
  );
}

function rewriteAllowedModuleSpecifiers(
  source: string,
  sourceFile: ts.SourceFile,
): string {
  const edits = sourceFile.statements.flatMap((statement) => {
    const moduleSpecifier =
      ts.isImportDeclaration(statement) ||
      ts.isExportDeclaration(statement)
        ? statement.moduleSpecifier
        : undefined;
    if (moduleSpecifier === undefined) return [];

    const moduleName = getModuleName(moduleSpecifier);
    const resolvedUrl =
      moduleName === "zod"
        ? ZOD_MODULE_URL
        : moduleName === "open-charts"
          ? OPEN_CHARTS_MODULE_URL
          : undefined;
    if (resolvedUrl === undefined) return [];
    return [{
      position: moduleSpecifier.getStart(),
      end: moduleSpecifier.end,
      text: JSON.stringify(resolvedUrl),
    }];
  });
  return [...edits]
    .sort((left, right) => right.position - left.position)
    .reduce(
      (result, edit) =>
        `${result.slice(0, edit.position)}${edit.text}${result.slice(edit.end)}`,
      source,
    );
}

function formatDiagnostic(diagnostic: ts.Diagnostic): string {
  const message = ts.flattenDiagnosticMessageText(diagnostic.messageText, "\n");
  if (!diagnostic.file || diagnostic.start === undefined) return message;

  const { line, character } =
    diagnostic.file.getLineAndCharacterOfPosition(diagnostic.start);
  return `${line + 1}:${character + 1} ${message}`;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isFiniteNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function log(options: CompileOptions, message: string): void {
  options.log?.(message);
}

function failure(message: string, options: CompileOptions): CompileResponse {
  log(options, `Compilation failed: ${message}`);
  return { ok: false, errors: [message] };
}
