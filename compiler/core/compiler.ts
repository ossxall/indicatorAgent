import * as ts from "typescript";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { ChartGenerator, type ChartDocument, type OHLCV } from "open-charts";
import { createOHLCV } from "../utils.js";
import type {
  CompileResponse,
  SourceValidationResponse,
} from "./types.js";

const OHLCV_BAR_COUNT = 1_000;
const MAX_SOURCE_LENGTH = 200_000;
const COMPILER_DIRECTORY = dirname(fileURLToPath(import.meta.url));
const ZOD_MODULE_URL = import.meta.resolve("zod");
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

type ContractModule = {
  run?: (context: ContractContext) => unknown | Promise<unknown>;
};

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
      return failure(
        "Only `import { z } from \"zod\"` is allowed. ChartGenerator and ohlcvData are supplied to run(context).",
        options,
      );
    }

    if (containsDynamicImport(sourceFile)) {
      return failure(
        "Dynamic imports are not allowed in a contract. Use the values provided to run(context).",
        options,
      );
    }

    log(options, "Transpiling TypeScript to JavaScript.");
    const runtimeSource = rewriteZodImports(source, imports);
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
    log(options, "Type-checking the complete run(context) contract.");
    const typeErrors = typeCheckContract(source, sourceFile);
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

    if (typeof contract.run !== "function") {
      return failure("Contract must export a run(context) function.", options);
    }

    log(options, `Preparing ${OHLCV_BAR_COUNT} OHLCV bars and the chart API.`);
    const ohlcvData = Object.freeze(
      createOHLCV(OHLCV_BAR_COUNT).map((bar) => Object.freeze(bar)),
    );
    log(options, "Executing run(context).");
    const result = await contract.run(
      Object.freeze({ ChartGenerator, ohlcvData }),
    );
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

function typeCheckContract(source: string, sourceFile: ts.SourceFile): string[] {
  const runFunction = sourceFile.statements.find(
    (statement): statement is ts.FunctionDeclaration =>
      ts.isFunctionDeclaration(statement) &&
      statement.name?.text === "run" &&
      statement.modifiers?.some(
        (modifier) => modifier.kind === ts.SyntaxKind.ExportKeyword,
      ) === true,
  );
  if (!runFunction || runFunction.parameters.length !== 1) {
    return [
      "Contract must export a run(context) function with exactly one context parameter.",
    ];
  }

  const parameter = runFunction.parameters[0];
  if (!parameter?.name) {
    return ["Contract run(context) must declare its context parameter."];
  }

  const edits: Array<{ position: number; text: string }> = [];
  if (!parameter.type) {
    edits.push({
      position: parameter.name.end,
      text: ": __ContractContext",
    });
  }
  const typedSource = applyEdits(source, edits);
  const checkSource = `${typedSource}

type __ContractContext = {
  readonly ChartGenerator: typeof import("open-charts").ChartGenerator;
  readonly ohlcvData: readonly import("open-charts").OHLCV[];
};
const __checkedRun: (
  context: __ContractContext,
) => import("open-charts").ChartDocument | Promise<import("open-charts").ChartDocument> = run;
`;
  const checkFileName = resolve(COMPILER_DIRECTORY, "__contract_check__.ts");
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
  return ts.getPreEmitDiagnostics(program).map(formatDiagnostic);
}

function typeCheckCalculation(source: string): string[] {
  const checkFileName = resolve(COMPILER_DIRECTORY, "__calculation_check__.ts");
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
          source,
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
    resolve(fileName) === checkFileName ? source : originalReadFile(fileName);

  const program = ts.createProgram([checkFileName], compilerOptions, host);
  return ts.getPreEmitDiagnostics(program).map(formatDiagnostic);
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

function isZodImport(statement: ts.ImportDeclaration): boolean {
  const clause = statement.importClause;
  if (
    statement.moduleSpecifier.getText().slice(1, -1) !== "zod" ||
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

function rewriteZodImports(
  source: string,
  imports: readonly ts.Statement[],
): string {
  const edits = imports.flatMap((statement) => {
    if (!ts.isImportDeclaration(statement)) return [];
    const moduleSpecifier = statement.moduleSpecifier;
    return [{
      position: moduleSpecifier.getStart(),
      end: moduleSpecifier.end,
      text: JSON.stringify(ZOD_MODULE_URL),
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
