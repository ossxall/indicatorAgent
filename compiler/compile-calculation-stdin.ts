import { validateCalculationModule } from "./core/compiler.js";
import type { SourceValidationResponse } from "./core/types.js";

const chunks: Buffer[] = [];
for await (const chunk of process.stdin) {
  chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
}

let result: SourceValidationResponse;
try {
  result = validateCalculationModule(Buffer.concat(chunks).toString("utf8"));
} catch (error) {
  result = {
    ok: false,
    errors: [error instanceof Error ? error.message : String(error)],
  };
}
process.stdout.write(JSON.stringify(result));
