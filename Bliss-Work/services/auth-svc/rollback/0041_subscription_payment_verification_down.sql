-- Rollback of 0041. Run by hand, never by the startup runner. Dropping the evidence table and the column returns the
-- application to "a future period end is enough", so only do this together with the previous auth-svc release.
DROP TABLE IF EXISTS subscription_payments;
ALTER TABLE organization_subscriptions DROP CONSTRAINT IF EXISTS organization_subscriptions_member_limit_max;
ALTER TABLE organization_subscriptions DROP COLUMN IF EXISTS payment_verified_subscription_id;
