-- Organisation-level recovery from a RESTORED FULL-CLUSTER copy (Option B in BLISSWORK_ORGANISATION_RECOVERY_DESIGN.md).
--
-- Installed ONLY into the disposable scratch cluster that scripts/restore-test.sh restores a backup into (never production).
-- Per database it can:
--   org_recovery.extract(org)                       copy ONE organisation's rows (+ the dependent and parent rows they need) into schema
--                                                   `recovered`, then PROVE the extract is self-consistent: primary keys unique, every
--                                                   single-column foreign key satisfied inside the extract, non-empty `orgs` row in authdb.
--   org_recovery.rehearse_merge(org, other_org)     load `other_org`'s extract into an OCCUPIED target schema, merge `org`'s extract into it
--                                                   with ON CONFLICT DO NOTHING, and prove nothing of `other_org` (or of any shared row) changed
--                                                   and every row of `org` is present and identical. It never overwrites.
-- Scope and honesty: tables are classified from the catalog. A table with an `org_id` column is organisation-scoped; `orgs` is the root
-- (authdb); tables without `org_id` are pulled in only through foreign keys (dependents of an extracted parent, parents of an extracted
-- child, e.g. the shared `identities`/`roles`). Multi-column foreign keys and types without equality (json) are NOT handled: they are reported
-- in `errors`, which makes `ok` false -- never silently skipped. Event plumbing (outbox, consumed_events, idempotency_keys ...) carries no
-- organisation foreign key and is neither extracted nor claimed. Cross-DATABASE references (e.g. a message's user id living in authdb) have no
-- foreign key and are not verified here (documented limitation).
CREATE SCHEMA IF NOT EXISTS org_recovery;

CREATE OR REPLACE FUNCTION org_recovery.base_tables() RETURNS SETOF text LANGUAGE sql STABLE AS $$
  SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
   WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p') AND NOT c.relispartition ORDER BY 1
$$;

CREATE OR REPLACE FUNCTION org_recovery.extract(p_org uuid, p_schema text DEFAULT 'recovered') RETURNS jsonb LANGUAGE plpgsql AS $$
DECLARE
  t text; fk record; n bigint; added bigint; rounds int := 0; changed boolean;
  counts jsonb := '{}'::jsonb; errs jsonb := '[]'::jsonb; orphans jsonb := '[]'::jsonb; fkc int := 0; pkc int := 0; total bigint := 0;
  kr record; org_rows bigint := 0;
BEGIN
  EXECUTE format('DROP SCHEMA IF EXISTS %I CASCADE', p_schema);
  EXECUTE format('CREATE SCHEMA %I', p_schema);
  FOR t IN SELECT org_recovery.base_tables() LOOP
    EXECUTE format('CREATE TABLE %I.%I (LIKE public.%I INCLUDING DEFAULTS)', p_schema, t, t);
  END LOOP;

  -- 1. the organisation's own rows
  FOR t IN SELECT org_recovery.base_tables() LOOP
    IF EXISTS (SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name=t AND column_name='org_id') THEN
      EXECUTE format('INSERT INTO %I.%I SELECT * FROM public.%I WHERE org_id::text = $1::text', p_schema, t, t) USING p_org;
      GET DIAGNOSTICS n = ROW_COUNT;
      IF n > 0 THEN counts := counts || jsonb_build_object(t, n); END IF;
    END IF;
  END LOOP;
  IF to_regclass('public.orgs') IS NOT NULL AND NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='orgs' AND column_name='org_id') THEN
    EXECUTE format('INSERT INTO %I.orgs SELECT * FROM public.orgs WHERE id::text = $1::text', p_schema) USING p_org;
    GET DIAGNOSTICS org_rows = ROW_COUNT;
    counts := counts || jsonb_build_object('orgs', org_rows);
  END IF;

  -- 2. foreign-key closure to a fixed point: parents needed by extracted children, children (dependents) of extracted parents
  LOOP
    rounds := rounds + 1; changed := false;
    FOR fk IN
      SELECT con.conname, c.relname AS child, p.relname AS parent, ca.attname AS ccol, pa.attname AS pcol, cardinality(con.conkey) AS ncols
        FROM pg_constraint con
        JOIN pg_class c ON c.oid = con.conrelid JOIN pg_class p ON p.oid = con.confrelid
        JOIN pg_namespace cn ON cn.oid = c.relnamespace JOIN pg_namespace pn ON pn.oid = p.relnamespace
        JOIN pg_attribute ca ON ca.attrelid = c.oid AND ca.attnum = con.conkey[1]
        JOIN pg_attribute pa ON pa.attrelid = p.oid AND pa.attnum = con.confkey[1]
       WHERE con.contype = 'f' AND cn.nspname = 'public' AND pn.nspname = 'public' AND NOT c.relispartition AND NOT p.relispartition
    LOOP
      IF fk.ncols > 1 THEN
        IF rounds = 1 THEN errs := errs || jsonb_build_array(format('unsupported multi-column foreign key %s on %s', fk.conname, fk.child)); END IF;
        CONTINUE;
      END IF;
      BEGIN
        EXECUTE format('INSERT INTO %1$I.%2$I SELECT * FROM (SELECT p.* FROM public.%2$I p WHERE p.%4$I IN (SELECT %3$I FROM %1$I.%5$I WHERE %3$I IS NOT NULL) EXCEPT SELECT * FROM %1$I.%2$I) x',
                       p_schema, fk.parent, fk.ccol, fk.pcol, fk.child);
        GET DIAGNOSTICS added = ROW_COUNT;
        IF added > 0 THEN changed := true; counts := counts || jsonb_build_object(fk.parent, COALESCE((counts->>fk.parent)::bigint, 0) + added); END IF;
        EXECUTE format('INSERT INTO %1$I.%2$I SELECT * FROM (SELECT c.* FROM public.%2$I c WHERE c.%3$I IN (SELECT %4$I FROM %1$I.%5$I WHERE %4$I IS NOT NULL) EXCEPT SELECT * FROM %1$I.%2$I) x',
                       p_schema, fk.child, fk.ccol, fk.pcol, fk.parent);
        GET DIAGNOSTICS added = ROW_COUNT;
        IF added > 0 THEN changed := true; counts := counts || jsonb_build_object(fk.child, COALESCE((counts->>fk.child)::bigint, 0) + added); END IF;
      EXCEPTION WHEN others THEN
        errs := errs || jsonb_build_array(format('closure over %s -> %s failed: %s', fk.child, fk.parent, SQLERRM));
      END;
    END LOOP;
    EXIT WHEN NOT changed OR rounds >= 12;
  END LOOP;

  -- 3. PROVE the extract: primary keys unique, foreign keys satisfied
  FOR kr IN SELECT cl.relname AS tbl, pg_get_constraintdef(con.oid) AS def FROM pg_constraint con JOIN pg_class cl ON cl.oid = con.conrelid
            JOIN pg_namespace n ON n.oid = cl.relnamespace WHERE con.contype = 'p' AND n.nspname = 'public' AND NOT cl.relispartition LOOP
    BEGIN
      EXECUTE format('ALTER TABLE %I.%I ADD %s', p_schema, kr.tbl, kr.def);
      pkc := pkc + 1;
    EXCEPTION WHEN others THEN
      errs := errs || jsonb_build_array(format('primary key of %s is not unique in the extract: %s', kr.tbl, SQLERRM));
    END;
  END LOOP;
  FOR fk IN
    SELECT con.conname, c.relname AS child, p.relname AS parent, ca.attname AS ccol, pa.attname AS pcol
      FROM pg_constraint con JOIN pg_class c ON c.oid = con.conrelid JOIN pg_class p ON p.oid = con.confrelid
      JOIN pg_namespace cn ON cn.oid = c.relnamespace JOIN pg_namespace pn ON pn.oid = p.relnamespace
      JOIN pg_attribute ca ON ca.attrelid = c.oid AND ca.attnum = con.conkey[1] JOIN pg_attribute pa ON pa.attrelid = p.oid AND pa.attnum = con.confkey[1]
     WHERE con.contype = 'f' AND cn.nspname = 'public' AND pn.nspname = 'public' AND cardinality(con.conkey) = 1 AND NOT c.relispartition AND NOT p.relispartition
  LOOP
    EXECUTE format('SELECT count(*) FROM %1$I.%2$I c WHERE c.%3$I IS NOT NULL AND NOT EXISTS (SELECT 1 FROM %1$I.%4$I p WHERE p.%5$I = c.%3$I)',
                   p_schema, fk.child, fk.ccol, fk.parent, fk.pcol) INTO n;
    fkc := fkc + 1;
    IF n > 0 THEN orphans := orphans || jsonb_build_array(jsonb_build_object('fk', fk.conname, 'child', fk.child, 'parent', fk.parent, 'orphans', n)); END IF;
  END LOOP;
  FOR t IN SELECT jsonb_object_keys(counts) LOOP total := total + (counts->>t)::bigint; END LOOP;
  RETURN jsonb_build_object('org', p_org, 'tables', counts, 'rows', total, 'fk_checked', fkc, 'pk_checked', pkc, 'orphans', orphans, 'errors', errs,
                            'orgs_row', org_rows, 'ok', (jsonb_array_length(errs) = 0 AND jsonb_array_length(orphans) = 0));
END $$;

CREATE OR REPLACE FUNCTION org_recovery.rehearse_merge(p_org uuid, p_other uuid) RETURNS jsonb LANGUAGE plpgsql AS $$
DECLARE
  t text; n bigint; ins bigint := 0; missing bigint := 0; other_changed bigint := 0; other_rows bigint := 0; ex jsonb; kr record;
BEGIN
  DROP SCHEMA IF EXISTS rt_target CASCADE; DROP SCHEMA IF EXISTS rt_other CASCADE;
  CREATE SCHEMA rt_target;
  FOR t IN SELECT org_recovery.base_tables() LOOP
    EXECUTE format('CREATE TABLE rt_target.%I (LIKE public.%I INCLUDING DEFAULTS)', t, t);   -- the OCCUPIED target (no foreign keys: it is a merge surface)
  END LOOP;
  FOR kr IN SELECT cl.relname AS tbl, pg_get_constraintdef(con.oid) AS def FROM pg_constraint con JOIN pg_class cl ON cl.oid = con.conrelid
            JOIN pg_namespace ns ON ns.oid = cl.relnamespace WHERE con.contype = 'p' AND ns.nspname = 'public' AND NOT cl.relispartition LOOP
    EXECUTE format('ALTER TABLE rt_target.%I ADD %s', kr.tbl, kr.def);   -- keys are what make ON CONFLICT mean "the row already exists"
  END LOOP;
  -- occupy the target with ANOTHER organisation's data (plus the shared rows it needs), remember exactly what went in
  ex := org_recovery.extract(p_other, 'rt_other');
  FOR t IN SELECT org_recovery.base_tables() LOOP
    EXECUTE format('INSERT INTO rt_target.%I SELECT * FROM rt_other.%I', t, t);
    GET DIAGNOSTICS n = ROW_COUNT; other_rows := other_rows + n;
  END LOOP;
  -- now merge the organisation being recovered; existing rows are never touched
  ex := org_recovery.extract(p_org, 'recovered');
  FOR t IN SELECT org_recovery.base_tables() LOOP
    EXECUTE format('INSERT INTO rt_target.%I SELECT * FROM recovered.%I ON CONFLICT DO NOTHING', t, t);
    GET DIAGNOSTICS n = ROW_COUNT; ins := ins + n;
  END LOOP;
  FOR t IN SELECT org_recovery.base_tables() LOOP
    -- every row of the recovered organisation must now be present and IDENTICAL in the target (a different row under the same key = a conflict we refuse)
    EXECUTE format('SELECT count(*) FROM (SELECT * FROM recovered.%I EXCEPT SELECT * FROM rt_target.%I) x', t, t) INTO n; missing := missing + n;
    -- nothing the other organisation (or a shared row) had may have changed
    EXECUTE format('SELECT count(*) FROM (SELECT * FROM rt_other.%I EXCEPT SELECT * FROM rt_target.%I) x', t, t) INTO n; other_changed := other_changed + n;
  END LOOP;
  RETURN jsonb_build_object('org', p_org, 'other_org', p_other, 'other_rows_before', other_rows, 'inserted', ins, 'recovered_rows_missing_or_different', missing,
                            'other_rows_changed', other_changed, 'ok', (missing = 0 AND other_changed = 0));
END $$;
