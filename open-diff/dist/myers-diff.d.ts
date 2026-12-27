export type DiffType = "equal" | "insert" | "delete";
export interface DiffLine {
    type: DiffType;
    value: string;
}
export interface DiffOptions {
    /** Distancia máxima de edición antes de usar el fallback. */
    maxEditDistance?: number;
}
/** API pública: compara dos textos y devuelve las líneas del diff. */
export declare function diffLines(oldText: string, newText: string, options?: DiffOptions): DiffLine[];
