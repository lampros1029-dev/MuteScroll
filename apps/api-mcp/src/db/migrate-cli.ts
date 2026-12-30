import { logEvent } from "../log.js";
import { logApplied, migrationErrorDetail, runMigrations } from "./migrate.js";
import { createPool } from "./pool.js";

/** `npm run migrate -w @mutescroll/api-mcp`. Reads DATABASE_URL from the environment; never prints it. */
async function main(): Promise<void> {
  const connectionString = process.env["DATABASE_URL"]?.trim();
  if (connectionString === undefined || connectionString === "") {
    console.error("DATABASE_URL is not set.");
    process.exitCode = 1;
    return;
  }
  const pool = createPool({ connectionString, maxConnections: 1 });
  try {
    logApplied(await runMigrations(pool));
  } catch (error) {
    logEvent("db.migration_failed", { error: migrationErrorDetail(error) });
    process.exitCode = 1;
  } finally {
    await pool.end();
  }
}

void main();
