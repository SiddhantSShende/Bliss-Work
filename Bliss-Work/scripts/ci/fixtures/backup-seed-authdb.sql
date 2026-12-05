-- Two organisations with realistic cross-table data, for scripts/ci/backup-restore-selftest.sh (disposable database only).
-- A = aaaaaaaa-..., B = bbbbbbbb-...  Organisation A has a PENDING billing deletion job (so the restore test must prove A recoverable).
INSERT INTO identities (id, email_bidx, password_hash) VALUES
  ('10000000-0000-4000-8000-000000000001', '\x0101', 'x'), ('10000000-0000-4000-8000-000000000002', '\x0202', 'x'),
  ('10000000-0000-4000-8000-000000000003', '\x0303', 'x');
INSERT INTO orgs (id, name, slug) VALUES
  ('aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa', 'Org A', 'org-a'), ('bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb', 'Org B', 'org-b');
INSERT INTO users (id, org_id, username, password_hash) VALUES
  ('a1000000-0000-4000-8000-000000000001', 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa', 'alice', 'x'),
  ('a1000000-0000-4000-8000-000000000002', 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa', 'alan', 'x'),
  ('b1000000-0000-4000-8000-000000000001', 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb', 'bob', 'x');
INSERT INTO user_roles (user_id, role_id, org_id) SELECT 'a1000000-0000-4000-8000-000000000001', id, 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa' FROM roles WHERE name = 'org_admin';
INSERT INTO user_roles (user_id, role_id, org_id) SELECT 'b1000000-0000-4000-8000-000000000001', id, 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb' FROM roles WHERE name = 'org_admin';
INSERT INTO org_keys (org_id, key_version, wrapped_dek) VALUES ('aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa', 1, '\xaa'), ('bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb', 1, '\xbb');
INSERT INTO organization_subscriptions (org_id) VALUES ('aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa') ON CONFLICT DO NOTHING;
INSERT INTO organization_subscriptions (org_id) VALUES ('bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb') ON CONFLICT DO NOTHING;
INSERT INTO organization_deletion_jobs (id, org_id, scheduled_at, reason) VALUES
  ('d0000000-0000-4000-8000-000000000001', 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa', now() + interval '1 day', 'subscription_unpaid');
