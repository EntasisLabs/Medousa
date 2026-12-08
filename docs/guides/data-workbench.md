# Data Workbench in Medousa Native

Native's **Data** destination is workshop-bound. A workshop owner can browse tables and views, inspect column types, preview rows, and run or cancel a read-only query. Data supports disposable SQLite fixtures, SQL Server, and PostgreSQL. Connections live in the daemon's memory and expire when it restarts.

## Connect to SQL Server

1. Open **Data** from a local workshop connection and choose **SQL Server**. Use **Add a data connection** in the sidebar if you already have a connection.
2. Enter the server's DNS name or IPv4 address as seen by the daemon, its TCP port, the database name, and a dedicated SQL login with `SELECT` permission on the tables or views you want to browse. By default, the daemon verifies the server certificate against its trust store and the host you enter. For a development server you control with a self-signed certificate, enable **Trust server certificate** before clicking **Connect**. This connection still uses TLS and skips certificate verification. Keep the option off for production.
3. Select **Connect**, then select a table or view to preview rows and expand its columns. The explorer shows schema-qualified names such as `[sales].[orders]`. Run a single T-SQL `SELECT` or CTE using **Run**, and use **Export** to save the current result as CSV or JSON.
4. Select another connection in the sidebar to switch databases. Each connection keeps its own editor draft while the view is open. **Remove connection** drops the current connection and its credentials from the workshop.

The server login controls data access. Data admits a supported single read-only statement against the selected database and applies separate five-second login and command deadlines. It returns up to 200 rows, 20 preview rows, and 256 KiB per response. Exact decimals and money values are represented as strings. Cast XML or other unsupported values to a bounded text type before returning them from a query. SQL Server connections are owner-only in this preview.

### SQL Server smoke test

Use a disposable TLS-enabled SQL Server instance. If it uses a self-signed certificate, set `MEDOUSA_TEST_MSSQL_TRUST_SERVER_CERTIFICATE=1` to exercise the development option in the Rust smoke test. In its test database, create two tables with one row each and grant read access to a dedicated database user mapped to a SQL login. Replace `medousa_reader` with that user name.

```sql
CREATE SCHEMA sales;
GO
CREATE TABLE dbo.orders(id int NOT NULL);
CREATE TABLE sales.orders(id int NOT NULL);
INSERT INTO dbo.orders VALUES (1);
INSERT INTO sales.orders VALUES (2);
GRANT SELECT ON dbo.orders TO medousa_reader;
GRANT SELECT ON sales.orders TO medousa_reader;
```

Open the two tables in Native and check that each preview shows its own row. Try `SELECT TOP (1) * FROM sales.orders`, then verify that a write is rejected. The opt-in Rust smoke test also exercises exact decimals, truncation, cancellation, and a subsequent query. Set `MEDOUSA_TEST_MSSQL_HOST`, `MEDOUSA_TEST_MSSQL_DATABASE`, `MEDOUSA_TEST_MSSQL_USERNAME`, and `MEDOUSA_TEST_MSSQL_PASSWORD` in the test process environment. Set `MEDOUSA_TEST_MSSQL_PORT` if the instance uses a port other than 1433.

```sh
cargo test --locked -p medousa-data live_sql_server_browses_runs_truncates_and_cancels -- --ignored
```

## Connect to PostgreSQL

1. From a local workshop connection, open **Data**, then choose **PostgreSQL**. If a connection is already selected, choose **Add a data connection** in the sidebar first.
2. Enter the host, port (5432 by default), database, and a dedicated login with schema `USAGE` and table or view `SELECT` permissions. Use **Trust server certificate** for a self-signed development server you control. The connection requires TLS.
3. Select **Connect**. Select a schema-qualified table or view to see its columns and preview rows. Use **Run** for one PostgreSQL SELECT or CTE, **Cancel** to stop it, and **Export** for CSV or JSON. Each connection keeps its own query draft while the view is open.

The daemon runs queries in read-only transactions with a five-second command deadline. The preview limit is 20 rows. A query returns up to 200 rows and 256 KiB. Exact `numeric` values are represented as strings. Cast unsupported column types, such as arrays, to text before returning them from a query.

### PostgreSQL smoke test

Use two disposable TLS-enabled PostgreSQL servers on different ports. In both databases, create a login with permission to read the fixture. The following `psql` script assumes that login is named `medousa_reader`. Set `marker` to 101 on the first server and 201 on the second.

```sql
CREATE SCHEMA reporting;
CREATE SCHEMA sales;
CREATE TABLE reporting.orders(id integer NOT NULL);
CREATE TABLE sales.orders(id integer NOT NULL);
CREATE VIEW sales.visible_orders AS SELECT id FROM sales.orders;
CREATE TABLE public.hidden_orders(id integer NOT NULL);
INSERT INTO reporting.orders VALUES (:marker);
INSERT INTO sales.orders VALUES (:marker + 1);
GRANT USAGE ON SCHEMA reporting, sales TO medousa_reader;
GRANT SELECT ON reporting.orders, sales.orders, sales.visible_orders TO medousa_reader;
```

Set `MEDOUSA_TEST_POSTGRES_HOST`, `MEDOUSA_TEST_POSTGRES_PORT`, `MEDOUSA_TEST_POSTGRES_SECOND_PORT`, `MEDOUSA_TEST_POSTGRES_DATABASE`, `MEDOUSA_TEST_POSTGRES_USERNAME`, and `MEDOUSA_TEST_POSTGRES_PASSWORD` in the test environment. For a self-signed fixture, also set `MEDOUSA_TEST_POSTGRES_TRUST_SERVER_CERTIFICATE=1`.

```sh
cargo test --locked -p medousa-data live_postgres_browse_switch_and_cancel -- --ignored
```

To test the Native controls, point `MEDOUSA_DATA_SMOKE_ADDR` and `MEDOUSA_DATA_SMOKE_TOKEN_FILE` at a disposable local daemon with an empty Data View. Use the same PostgreSQL fixture environment.

```sh
cargo test --locked --manifest-path apps/medousa-native/Cargo.toml headless_postgres_browses_switches_and_cancels -- --ignored
```

## Disposable SQLite fixture

SQLite registration supports closed, standalone fixtures on Unix. The following smoke test also covers the SQLite-only saved chart and Bot grant.

### Native smoke test (disposable workshop only)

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
4. Run `WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<1000000000) SELECT sum(x) FROM n`. Click **Cancel** immediately. Expect cancellation (otherwise the short deadline wins). Run `SELECT 1` to verify the worker slot is available again. Leave the fixture registered for the chart test.

5. Before revoking the fixture, copy the ID of a disposable Bot from this workshop. In Data, enter that ID and select **Grant query + status**. In a human-started turn with that Bot, ask it to use `cognition_data` to list the granted connection and save weekly signups. The saved-query receipt contains a version and IDs, not database rows. A regular chat without the admitted Bot cannot use the connection. Return to Data and click **Refresh chart**. Use the chart from the Bot's saved query; you do not need to click **Save weekly signups** yourself.
6. Update the same disposable file in place and close SQLite before continuing:

   ```sh
   python3 - "$smoke/signups.sqlite" <<'PY'
   import sqlite3, sys
   db = sqlite3.connect(sys.argv[1])
   db.execute("INSERT INTO signups VALUES ('2026-12-03')")
   db.commit()
   db.close()
   PY
   ```

   Click **Reload fixture data**, then **Refresh chart**. The first bar should change from 2 to 3. This uses the same saved-query version against the new snapshot. Click **Clear Bot access** and ask the Bot to repeat the operation; expect denial. Click **Revoke** to remove the connection and saved query. If another owner view was already displaying the chart, its periodic authorization check should clear it without running a new SQL query.

## Integration notes

- The Rust SDK's `data()` client uses the declared `data.*` routes. HTTP handlers resolve the authenticated workshop owner; clients cannot provide a caller identity. The Bot adapter uses the daemon-admitted Bot identity on a human-started owner turn, never the owner's connection access. The service requires a connection-scoped query grant and separately checks result-context permission. In this preview, the model receives completion status and opaque handles only—not rows, inferred chart values, or database paths. Granting a different Bot replaces the one existing Bot grant.
- The chart binds to an exact saved query ID and version, reauthorizes the refresher, and never borrows the creator's identity. Native does not publish it. Native immediately clears the chart when leaving Data or losing its workshop binding; if a remote change is not already known to Native, the connected view detects it on its next authorization check, with a one-second request timeout. An in-place fixture reload invalidates the previous snapshot without deleting the saved query. A replacement file must be revoked and registered again.
- SQLite opens only a private read-only snapshot made from a confined regular-file handle. Each run verifies the source; the service caps results at 200 rows (20 for preview) and 256 KiB, with one execution slot and a two-second SQLite execution deadline. BLOB values show only their lengths. Clients generate a fresh UUID per execution and send the same connection and run IDs when cancelling.

## Automated verification

```sh
cargo test --locked -p medousa-data
cargo test --locked -p medousa --lib sdk_and_admitted_bot_share_the_disposable_workbench
cargo test --locked -p medousa --lib checked_in_contract_artifacts_match_generation
cargo test --locked --manifest-path apps/medousa-native/Cargo.toml invalidated_chart_drops_series_and_stops_monitor
```

The loopback test mounts the production Data routes, drives them through the Rust SDK, and invokes the same typed Bot adapter against the same disposable service. It supplies identities at the authenticated middleware and turn-admission seams; it doesn't exercise credential pairing, model inference, or the Native window compositor.
