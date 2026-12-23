import * as ts from "typescript";
import { ChartGenerator, type ChartDocument, type OHLCV } from "open-charts";
import { createOHLCV } from "../utils.js";
import type { CompileResponse } from "./types.js";

const OHLCV_BAR_COUNT = 1_000;
const MAX_SOURCE_LENGTH = 200_000;
const SERIES_TYPES = new Set([
  "candles",
  "line",
  "step",
  "dots",
  "area",
  "histogram",
  "profile",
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

    if (
      sourceFile.statements.some(
        (statement) =>
          ts.isImportDeclaration(statement) ||
          ts.isImportEqualsDeclaration(statement),
      )
    ) {
      return failure(
        "Contract imports are supplied by the compiler. Use the values provided to run(context).",
        options,
      );
    }

    log(options, "Transpiling TypeScript to JavaScript.");
    const transpiled = ts.transpileModule(source, {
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

  const chartIds = new Set<string>();
  for (const chart of document.charts) {
    if (
      !isRecord(chart) ||
      typeof chart.id !== "string" ||
      chart.id.trim().length === 0 ||
      typeof chart.title !== "string" ||
      !Array.isArray(chart.series)
    ) {
      throw new TypeError("Each chart must have an id, title, and series array.");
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
        typeof series.color !== "string" ||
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
  for (const [index, point] of data.entries()) {
    if (!isRecord(point) || !isFiniteNumber(point.time)) {
      throw new TypeError(
        `Series '${series.id}' in chart '${chartId}' has an invalid point at index ${index}.`,
      );
    }

    if (series.type === "candles") {
      const candleFields = ["open", "high", "low", "close", "volume"];
      if (candleFields.some((field) => !isFiniteNumber(point[field]))) {
        throw new TypeError(
          `Candle series '${series.id}' contains invalid OHLCV data.`,
        );
      }
      continue;
    }

    if (series.type === "profile") continue;

    if (point.value !== null && !isFiniteNumber(point.value)) {
      throw new TypeError(
        `Value series '${series.id}' contains a non-finite value.`,
      );
    }
  }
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
