import { Database } from "bun:sqlite"

const path = Bun.argv[2]
if (!path) {
  console.error("Usage: bun script/banyancode/cache-audit.ts <database-copy>")
  process.exit(1)
}

using db = new Database(path, { readonly: true })
const now = Date.now()
// Number assistant steps before applying the time window, including steps with no recorded usage.
const rows = db
  .query(
    `
  WITH steps AS (
    SELECT message.time_created,
           message.data ->> '$.model.providerID' AS provider,
           message.data ->> '$.model.id' AS model,
           message.data ->> '$.tokens.input' AS uncached,
           message.data ->> '$.tokens.cache.read' AS cache_read,
           message.data ->> '$.tokens.cache.write' AS cache_write,
           row_number() OVER (PARTITION BY message.session_id ORDER BY message.seq, message.id) AS step
    FROM session_message AS message
    JOIN session_v2 AS session ON session.id = message.session_id
    WHERE message.type = 'assistant'
      AND (session.fork_session_id IS NULL OR message.time_created >= session.time_created)
  ), totals AS (
    SELECT provider, model, count(*) AS steps,
           sum(uncached + coalesce(cache_read, 0) + coalesce(cache_write, 0)) AS input,
           sum(coalesce(cache_read, 0)) AS reads, sum(coalesce(cache_write, 0)) AS writes,
           count(*) FILTER (WHERE step > 1 AND cache_read IS NOT NULL) AS followups,
           count(*) FILTER (WHERE step > 1 AND cache_read = 0) AS misses
    FROM steps WHERE time_created BETWEEN ? AND ? AND uncached IS NOT NULL
    GROUP BY provider, model
  )
  SELECT provider, model, steps, input,
         round(100.0 * reads / nullif(input, 0), 2) AS 'read %',
         round(100.0 * writes / nullif(input, 0), 2) AS 'write %',
         round(100.0 * misses / nullif(followups, 0), 2) AS 'follow-up zero-read %'
  FROM totals ORDER BY provider, model
`,
  )
  .all(now - 14 * 24 * 60 * 60 * 1000, now)

console.log("Last 14 days; steps with recorded usage, grouped by requested provider/model.")
console.table(rows)
