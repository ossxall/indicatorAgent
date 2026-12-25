import type { ChartDocument, OHLCV } from "open-charts";

export interface ContractContext {
  readonly ChartGenerator: typeof import("open-charts").ChartGenerator;
  readonly ohlcvData: readonly OHLCV[];
}

export interface CompileSuccess {
  ok: true;
  document: ChartDocument;
}

export interface CompileFailure {
  ok: false;
  errors: string[];
}

export type CompileResponse = CompileSuccess | CompileFailure;

export interface SourceValidationSuccess {
  ok: true;
}

export interface SourceValidationFailure {
  ok: false;
  errors: string[];
}

export type SourceValidationResponse =
  | SourceValidationSuccess
  | SourceValidationFailure;
