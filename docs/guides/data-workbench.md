# Data Workbench preview: a disposable SQLite fixture

Native's **Data** destination is workshop-bound. It lets the workshop owner register one closed, standalone SQLite fixture, browse tables and views, inspect declared column types, preview rows, and run or cancel a single read-only statement. It does not connect to live, WAL-mode or remote databases. The profile is in memory and does not survive daemon restart. Registration is supported on Unix in this preview.

## Native smoke test (disposable workshop only)

1. Create a directory and generate the test fixture. The script prints the **canonical absolute path** to use in the Data view. Do not substitute a live database.

   ```sh
   smoke=$(mktemp -d)
   python3 - "$smoke" <<'PY'
   import pathlib, sqlite3, sys
   path = pathlib.Path(sys.argv[1]).resolve() / 'signups.sqlite'
   with sqlite3.connect(path) as db:
       db.executescript('''
           CREATE TABLE signups(at TEXT NOT NULL);
           INSERT INTO signups VALUES ('2026-12-01'), ('2026-12-02'), ('2026-12-08');
           CREATE VIEW signup_dates AS SELECT at FROM signups;
       ''')
   db.close()
   print(path)
   PY
   ```

2. Run the daemon in a **disposable user environment**, with no existing workshop, credentials or provider config loaded. Use a free loopback port; for example, `MEDOUSA_DATA_DIR="$smoke/daemon" cargo run -p medousa --bin medousa_daemon -- --bind 127.0.0.1:17419 --backend in-memory`. Connect a disposable Native profile to that workshop as its owner. Under **Settings → Workshops**, select that workshop as the source for **Data**. Return to Data and **Reload**.
3. Enter the printed path and a fixture label, then **Register fixture**. Select `signup_dates`, click **Columns**, then **Preview**. Expect one `TEXT` column (`at`) and three rows. Run:

   ```sql
   SELECT strftime('%Y-%W', at) AS week, count(*) AS signups
   FROM signup_dates GROUP BY 1 ORDER BY 1;
   ```

   Expect `2026-48 / 2` and `2026-49 / 1`. Verify `DELETE FROM signups RETURNING at` is rejected and preview still shows all three rows.
4. Run `WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<1000000000) SELECT sum(x) FROM n`. Click **Cancel** immediately. Expect cancellation (otherwise the short deadline wins). Run `SELECT 1` to verify the worker slot is available again. Click **Revoke** and verify the fixture disappears and reloading does not restore it.

## Integration notes

The `medousa-sdk` client exposes `data().connections/register/revoke/run/cancel`, backed by the declared daemon contract (`data.*`). Only registration accepts a path. Run and cancel take the same connection and run IDs; clients generate a fresh UUID for each run. SQLite only opens a private read-only snapshot made from a confined regular-file handle. Every run revalidates the original file identity and metadata. Revoke and register again to use a changed fixture. The service caps output at 200 rows (20 for preview) and 256 KiB of serialized results, with one execution slot and a two-second SQLite execution deadline. BLOB values show their length, not their contents. Results stay in Native's Data view and are not published.

**Agent and chart gap:** Agent tools are not registered. The service has an independent, default-deny agent-context grant exercised by `cargo test -p medousa-data agent_context_and_connection_revocations_are_independent`; this is a service test, not an agent smoke test. Do not give an agent an owner credential or use shell access as a workaround. The missing pieces are an admitted agent identity and context-only result channel, plus an exact saved-query binding and refresh-time authorization for the chart. There is no chart or refresh action in this increment.
