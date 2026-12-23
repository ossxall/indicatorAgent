import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { compileContract } from "./core/compiler.js";

const CONTRACT_PATH = fileURLToPath(new URL("./index.ts", import.meta.url));
const MAX_REQUEST_BYTES = 300_000;

class HttpError extends Error {
  constructor(
    message: string,
    readonly statusCode: number,
  ) {
    super(message);
  }
}

export function createCompilerServer() {
  let nextRequestId = 1;

  return createServer((request, response) => {
    const requestId = nextRequestId++;
    console.info(
      `[server:${requestId}] ${request.method ?? "UNKNOWN"} ${request.url ?? "/"}`,
    );

    void handleRequest(request, response, requestId).catch((error: unknown) => {
      const status = error instanceof HttpError ? error.statusCode : 500;
      const message =
        error instanceof Error ? error.message : "Unexpected compiler server error.";
      console.error(`[server:${requestId}] Request failed (${status}): ${message}`);
      sendJson(response, status, { error: message });
    });
  });
}

async function handleRequest(
  request: IncomingMessage,
  response: ServerResponse,
  requestId: number,
): Promise<void> {
  const requestUrl = new URL(
    request.url ?? "/",
    `http://${request.headers.host ?? "localhost"}`,
  );

  if (request.method === "GET" && requestUrl.pathname === "/api/contract") {
    const source = await readFile(CONTRACT_PATH, "utf8");
    const contract = extractContract(source);
    console.info(
      `[server:${requestId}] Loaded the editor contract (${contract.length} characters).`,
    );
    sendJson(response, 200, { source: contract });
    return;
  }

  if (request.method === "POST" && requestUrl.pathname === "/api/compile") {
    const body = await readJson(request);
    if (
      typeof body !== "object" ||
      body === null ||
      !("source" in body) ||
      typeof body.source !== "string"
    ) {
      throw new HttpError("Request body must contain a source string.", 400);
    }

    console.info(
      `[server:${requestId}] Received compile request (${body.source.length} source characters).`,
    );
    const result = await compileContract(body.source, {
      log: (message) => console.info(`[compiler:${requestId}] ${message}`),
    });
    if (result.ok) {
      console.info(
        `[server:${requestId}] Compilation succeeded; returning the chart document.`,
      );
    } else {
      console.info(
        `[server:${requestId}] Compilation returned ${result.errors.length} diagnostic(s).`,
      );
    }
    sendJson(response, 200, result);
    return;
  }

  console.info(`[server:${requestId}] No matching route.`);
  sendJson(response, 404, { error: "Not found." });
}

async function readJson(request: IncomingMessage): Promise<unknown> {
  const chunks: Buffer[] = [];
  let totalBytes = 0;

  for await (const chunk of request) {
    const buffer = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
    totalBytes += buffer.length;
    if (totalBytes > MAX_REQUEST_BYTES) {
      throw new HttpError("Request body is too large.", 413);
    }
    chunks.push(buffer);
  }

  try {
    return JSON.parse(Buffer.concat(chunks).toString("utf8")) as unknown;
  } catch {
    throw new HttpError("Request body must be valid JSON.", 400);
  }
}

function extractContract(fileContents: string): string {
  const startMarker = "// CONTRACT START";
  const endMarker = "// CONTRACT END";
  const start = fileContents.indexOf(startMarker);
  const end = fileContents.indexOf(endMarker, start + startMarker.length);

  if (start < 0 || end < 0) {
    throw new Error("Could not find the contract markers in test/compiler/index.ts.");
  }

  const contentStart = fileContents.indexOf("\n", start + startMarker.length);
  if (contentStart < 0 || contentStart >= end) {
    throw new Error("The contract block is empty.");
  }

  return fileContents.slice(contentStart + 1, end).trim();
}

function sendJson(
  response: ServerResponse,
  statusCode: number,
  payload: unknown,
): void {
  response.writeHead(statusCode, {
    "content-type": "application/json; charset=utf-8",
    "cache-control": "no-store",
  });
  response.end(JSON.stringify(payload));
}

const isMain =
  process.argv[1] !== undefined &&
  fileURLToPath(import.meta.url) === resolve(process.argv[1]);

if (isMain) {
  const port = Number(process.env.PORT ?? 4174);
  const host = process.env.HOST ?? "127.0.0.1";
  const server = createCompilerServer();

  server.listen(port, host, () => {
    console.info(`[server] Listening on http://${host}:${port}`);
  });
}
