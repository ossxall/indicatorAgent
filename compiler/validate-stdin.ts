import { compileContract } from "./core/compiler.js";

const chunks: Buffer[] = [];
for await (const chunk of process.stdin) {
  chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
}

try {
  const source = Buffer.concat(chunks).toString("utf8");
  const result = await compileContract(source);
  process.stdout.write(
    JSON.stringify(result.ok ? { ok: true } : result),
  );
} catch (error) {
  process.stdout.write(
    JSON.stringify({
      ok: false,
      errors: [error instanceof Error ? error.message : String(error)],
    }),
  );
}
