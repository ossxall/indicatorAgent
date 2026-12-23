import type { ChartDocument } from "open-charts";

export interface CompileSuccess {
  ok: true;
  document: ChartDocument;
}

export interface CompileFailure {
  ok: false;
  errors: string[];
}

export type CompileResponse = CompileSuccess | CompileFailure;
